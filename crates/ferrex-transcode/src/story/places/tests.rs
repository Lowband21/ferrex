use super::*;
use crate::inspect::{Effort, Stamp, inspect};
use crate::keyframes::KeyPoint;
use std::path::Path;

fn table(points: &[u64], start: f64) -> PictureIndex {
    PictureIndex::new(
        KeyframeIndex::new(
            points
                .iter()
                .map(|&time_ms| KeyPoint {
                    time_ms,
                    offset_kib: 0,
                })
                .collect(),
        ),
        start,
    )
}

#[test]
fn a_slow_indexed_start_does_not_pay_for_a_second_probe() {
    let [(_, direct), (_, retry)] = indexed_attempts(500, FRAME_TIME);
    let elapsed = Duration::from_millis(1_600);
    assert!(direct > elapsed);
    assert!(retry < elapsed);

    // Time used resolving the file is unavailable to either attempt.
    for left in [0, 1, 700, 2_101, 5_995] {
        let left = Duration::from_millis(left);
        let [(_, direct), (_, retry)] = indexed_attempts(500, left);
        assert!(retry <= direct);
        assert!(direct * 2 <= left);
    }
}

#[test]
fn seek_ahead_only_when_there_is_a_long_group_to_skip() {
    // The gaps use the file clock, independent of the playback origin.
    let index = table(&[880, 960, 1_920, 3_920, 13_920], 0.8805);
    assert_eq!(index.padding_ms(880_000), 0);
    assert_eq!(index.padding_ms(1_920_000), 0);
    assert_eq!(index.padding_ms(3_920_000), SEEK_PADDING_MS);
    assert_eq!(index.padding_ms(13_920_000), SEEK_PADDING_MS);
}

#[test]
fn indexed_pictures_stay_inside_the_moment_on_the_playback_clock() {
    let shifted = table(&[0, 3_501, 5_001, 15_001, 19_001, 52_000], 3.5009);
    assert_eq!(shifted.choose(0, 1_000, 3_000), 1_502);
    // This clock tick could refer to a frame before the desired entrance.
    assert_eq!(shifted.choose(1_501, 2_501, 3_000), 2_501);
    // Neither the next chapter nor the resume ceiling may be rounded up.
    assert_eq!(shifted.choose(0, 1_000, 1_502), 1_000);
    assert_eq!(shifted.choose(0, 1_000, 1_503), 1_502);
    assert_eq!(shifted.choose(5_000, 6_000, 11_502), 6_000);
    assert_eq!(shifted.choose(5_000, 6_000, 11_503), 11_502);
    // Do not use an opening fade or reach far into a long interval.
    assert_eq!(shifted.choose(0, 850, 1_100), 850);
    assert_eq!(shifted.choose(20_000, 21_000, 60_000), 21_000);
    assert_eq!(PictureIndex::default().choose(0, 1_100, 6_000), 1_100);
    let early = table(&[0, 3_400], -0.0505);
    assert_eq!(early.choose(1_000, 2_000, 4_000), 3_452);
    assert_eq!(early.choose(0, 0, 1), 0);
    for start in (0..20_000).step_by(37) {
        for len in [1, 4, 514, 10_000, 47_000] {
            let preferred = start + 1_500.min(len / 2);
            let pos = shifted.choose(start, preferred, start + len);
            assert!((start..start + len).contains(&pos));
        }
    }
}

fn routes() -> Routes {
    Routes::new(Tools::new("ffmpeg", "ffprobe"))
}

/// One picture is made at a time in the whole process, and a request waits
/// only half a second for its turn. Tests run side by side, so each one that
/// decodes takes this first. Otherwise a loaded machine makes the other Busy.
static DECODING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[test]
fn chapters_follow_the_presentation_clock() {
    let rows = b"9.5009\n6.900\nbogus\n7.750\n9.500\n12.0\nNaN\ninf\n";
    assert_eq!(starts(rows, 7_750_000, 4000).unwrap(), [0, 1750]);
    assert_eq!(starts(b"0\n-0.5", -500_000, 500).unwrap(), [0]);
    assert!(starts(b"", 0, 1).unwrap().is_empty());
    let too_many = "1\n".repeat(CHAPTER_LIMIT + 1);
    assert_eq!(starts(too_many.as_bytes(), 0, 2000), Err(Error::TooLarge));
}

#[tokio::test]
async fn admission_precedes_io() {
    let _turn = DECODING.lock().await;
    let routes = routes();
    let source = Source::new("missing".into(), Stamp::default());
    assert_eq!(still(&routes, &source, u64::MAX).await, Err(Error::Invalid));
    let busy = routes.begin_story().unwrap();
    assert_eq!(still(&routes, &source, 0).await, Err(Error::Busy));
    drop(busy);
    let mut limits = routes.limits();
    limits.convert = false;
    routes.limit(limits);
    assert_eq!(still(&routes, &source, 0).await, Err(Error::Unsupported));
    assert_eq!(routes.conversions(), 0);
}

// The cut is a second into the GOP. Display pixels are twice the coded
// width, and a title on either chapter must never reach the JPEG.
async fn movie(routes: &Routes, path: &Path, gop: &str) -> Source {
    let meta = path.with_extension("ffmeta");
    std::fs::write(
        &meta,
        ";FFMETADATA1\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=PRIVATE_1\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=PRIVATE_2\n",
    )
    .unwrap();
    let mut command = routes.tools().ffmpeg();
    command
        .args(["-v", "error", "-xerror", "-nostdin", "-n"])
        .args(["-f", "lavfi", "-i"])
        .arg(
            "color=red:size=160x90:rate=25:d=2,\
             drawbox=color=blue:t=fill:enable='gte(t,1)',setsar=2",
        )
        .args(["-f", "ffmetadata", "-i"])
        .arg(local_file(&meta))
        .args(["-map", "0:v:0", "-map_chapters", "1"])
        .args(["-metadata", "title=PRIVATE_FILM"])
        .args(["-c:v", "libx264", "-threads:v", "2"])
        .args(["-g", gop, "-sc_threshold", "0", "-bf", "3"])
        .arg(local_file(path));
    Tools::output(command, 4096, Duration::from_secs(30))
        .await
        .unwrap();
    let known = inspect(routes.tools(), path, Effort::Quick).await.unwrap();
    Source::new(path.to_owned(), known.stamp).with_facts(known.facts)
}

async fn pixel(routes: &Routes, path: &Path, image: Bytes) -> [u8; 3] {
    assert!(image.len() <= MAX_STILL_BYTES);
    assert!(!String::from_utf8_lossy(&image).contains("PRIVATE"));
    let jpg = path.with_extension("jpg");
    std::fs::write(&jpg, image).unwrap();
    let mut decoder = routes.tools().ffmpeg();
    decoder
        .args(["-v", "error", "-xerror", "-i"])
        .arg(local_file(&jpg))
        .args(["-threads:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24"])
        .arg("pipe:1");
    let rgb = Tools::output(decoder, 1 << 20, Duration::from_secs(20))
        .await
        .unwrap();
    assert_eq!(rgb.len(), 320 * 90 * 3);
    rgb[..3].try_into().unwrap()
}

#[tokio::test]
async fn place_stills_follow_the_cut_without_looking_a_frame_ahead() {
    let _turn = DECODING.lock().await;
    let routes = routes();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("film.mkv");
    let source = movie(&routes, &path, "100").await;
    assert_eq!(chapters(&routes, &source).await.unwrap(), [0, 1000]);
    let opening = still(&routes, &source, 0).await.unwrap();
    let red = still(&routes, &source, 999).await.unwrap();
    let blue = still(&routes, &source, 1000).await.unwrap();
    for frame in [opening, red] {
        let rgb = pixel(&routes, &path, frame).await;
        assert!(rgb[0] >= 200 && rgb[1] <= 40 && rgb[2] <= 40, "{rgb:?}");
    }
    let rgb = pixel(&routes, &path, blue).await;
    assert!(rgb[0] <= 40 && rgb[1] <= 40 && rgb[2] >= 200, "{rgb:?}");
    assert_eq!(still(&routes, &source, 3000).await, Err(Error::Invalid));
    std::fs::write(&path, b"other cut").unwrap();
    assert_eq!(chapters(&routes, &source).await, Err(Error::Changed));
    assert_eq!(still(&routes, &source, 1000).await, Err(Error::Changed));
    assert_eq!(routes.conversions(), 0);

    let path = dir.path().join("cut.mkv");
    let source = movie(&routes, &path, "25").await;
    let inspected =
        inspect(routes.tools(), &path, Effort::Quick).await.unwrap();
    let index = PictureIndex::new(inspected.keyframes, inspected.facts.start);
    let at = index.choose(0, 900, 2_000);
    assert_eq!(at, 1_001);
    let frame = indexed_still(&routes, &source, at, &index).await.unwrap();
    let rgb = pixel(&routes, &path, frame).await;
    assert!(rgb[0] <= 40 && rgb[1] <= 40 && rgb[2] >= 200, "{rgb:?}");
    // A wrong index must never leak blue from the very next millisecond.
    let wrong = table(&[998], 0.0);
    let (method, before) =
        read_picture(&routes, &source, 999, &wrong).await.unwrap();
    assert_eq!(method, PictureRead::Exact);
    let rgb = pixel(&routes, &path, before).await;
    assert!(rgb[0] >= 200 && rgb[1] <= 40 && rgb[2] <= 40, "{rgb:?}");
    std::fs::write(&path, b"other cut").unwrap();
    assert_eq!(
        indexed_still(&routes, &source, at, &index).await,
        Err(Error::Changed)
    );
    assert_eq!(routes.conversions(), 0);

    // One keyframe every two frames. Seeking ahead would cross several
    // keyframes and the cut to blue. Get red on the very first read.
    let path = dir.path().join("frequent.mkv");
    let source = movie(&routes, &path, "2").await;
    let index = table(&[880], 0.0);
    let at = index.choose(0, 880, 1_000);
    assert_eq!(at, 881);
    let (method, frame) =
        read_picture(&routes, &source, at, &index).await.unwrap();
    assert_eq!(method, PictureRead::Indexed(880_000));
    let rgb = pixel(&routes, &path, frame).await;
    assert!(rgb[0] >= 200 && rgb[1] <= 40 && rgb[2] <= 40, "{rgb:?}");

    // Also use the container's real, thinned index just after the cut.
    let inspected =
        inspect(routes.tools(), &path, Effort::Quick).await.unwrap();
    let dense = PictureIndex::new(inspected.keyframes, inspected.facts.start);
    let at = dense.choose(0, 1_040, 2_000);
    assert_eq!(at, 1_041);
    let (method, frame) =
        read_picture(&routes, &source, at, &dense).await.unwrap();
    assert_eq!(method, PictureRead::Indexed(1_040_000));
    let rgb = pixel(&routes, &path, frame).await;
    assert!(rgb[0] <= 40 && rgb[1] <= 40 && rgb[2] >= 200, "{rgb:?}");
    assert_eq!(routes.conversions(), 0);
}

// The start of a repeated HEVC sequence can be in the container index
// but missing from FFmpeg's keyframe-only output. Exercise both muxers
// and distinguish a direct hit from an expensive, visually identical
// fallback. Use a short clip so this runs in the regular suite.
#[tokio::test]
async fn indexed_hevc_enters_a_new_sequence_without_full_preroll() {
    let _turn = DECODING.lock().await;
    let routes = routes();
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("part.mkv");
    let mut encode = routes.tools().ffmpeg();
    encode
        .args(["-v", "error", "-xerror", "-nostdin", "-n"])
        .args(["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=24000/1001"])
        .args(["-frames:v", "96", "-c:v", "libx265", "-preset", "ultrafast"])
        .args(["-pix_fmt", "yuv420p10le", "-x265-params"])
        .arg("pools=2:frame-threads=2:keyint=48:min-keyint=48:scenecut=0:log-level=error")
        .arg(local_file(&part));
    Tools::output(encode, 4096, Duration::from_secs(30))
        .await
        .unwrap();
    for name in ["joined.mkv", "joined.mp4"] {
        let path = dir.path().join(name);
        let mut join = routes.tools().ffmpeg();
        join.args(["-v", "error", "-xerror", "-nostdin", "-n"])
            .args(["-stream_loop", "2", "-i"])
            .arg(local_file(&part))
            .args(["-map", "0:v", "-c", "copy"])
            .arg(local_file(&path));
        Tools::output(join, 4096, Duration::from_secs(30))
            .await
            .unwrap();
        let data = inspect(routes.tools(), &path, Effort::Quick).await.unwrap();
        let index = PictureIndex::new(data.keyframes, data.facts.start);
        let source = Source::new(path, data.stamp).with_facts(data.facts);
        for preferred in [2_000, 4_000, 8_000] {
            let at =
                index.choose(preferred - 1_000, preferred, preferred + 900);
            assert!(at.abs_diff(preferred) < 25, "{name} at {at}");
            let (method, frame) =
                read_picture(&routes, &source, at, &index).await.unwrap();
            assert!(
                matches!(method, PictureRead::Indexed(_)),
                "{name} at {at}: {method:?}"
            );
            assert!(jpeg(&frame));
        }
    }
    assert_eq!(routes.conversions(), 0);
}

#[tokio::test]
async fn a_rotated_film_fits_the_same_viewport_and_conversion_limit() {
    use ferrex_model::playback::plan::Quality;
    let routes = routes();
    let dir = tempfile::tempdir().unwrap();
    let source = movie(&routes, &dir.path().join("film.mkv"), "100").await;
    let mut media = source.resolve(&routes).await.unwrap();
    media.video.pixel_aspect = None;
    media.video.width = 3840;
    media.video.height = 2160;
    assert_eq!(target(&routes, &media).unwrap().size(), (960, 540));
    media.video.rotation = 90;
    assert_eq!(target(&routes, &media).unwrap().size(), (302, 540));
    let mut limits = routes.limits();
    limits.largest = Quality::P480;
    routes.limit(limits);
    assert_eq!(target(&routes, &media).unwrap().size(), (270, 480));
}

/// A repeatable cold-process comparison on generated moving pictures.
/// Report elapsed time rather than asserting a machine-specific threshold.
#[tokio::test]
#[ignore = "generates 1080p H.264 and 4K 10-bit HEVC with long GOPs"]
async fn indexed_preview_latency() {
    let _turn = DECODING.lock().await;
    let routes = routes();
    let dir = tempfile::tempdir().unwrap();
    for (name, size, codec) in [
        ("hd.mkv", "1920x1080", "libx264"),
        ("hd.mp4", "1920x1080", "libx264"),
        ("uhd.mkv", "3840x2160", "libx265"),
    ] {
        let path = dir.path().join(name);
        let mut command = routes.tools().ffmpeg();
        command
            .args(["-v", "error", "-xerror", "-nostdin", "-n"])
            .args([
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc2=size={size}:rate=24:d=13"),
            ])
            .args(["-c:v", codec, "-preset", "ultrafast", "-threads:v", "4"]);
        if codec == "libx265" {
            command.args(["-x265-params", "pools=3:frame-threads=3:keyint=240:min-keyint=240:scenecut=0:log-level=error", "-pix_fmt", "yuv420p10le"]);
        } else {
            command.args(["-g", "240", "-sc_threshold", "0", "-bf", "3"]);
        }
        command.arg(local_file(&path));
        Tools::output(command, 4096, Duration::from_secs(120))
            .await
            .unwrap();
        let facts =
            inspect(routes.tools(), &path, Effort::Quick).await.unwrap();
        let index = PictureIndex::new(facts.keyframes, facts.facts.start);
        let source = Source::new(path, facts.stamp).with_facts(facts.facts);
        let at = index.choose(8_840, 9_840, 13_000);
        assert!((9_990..=10_010).contains(&at), "{name} at {at}");
        for pass in 1..=3 {
            let before = Instant::now();
            let frame = still(&routes, &source, 9_840).await.unwrap();
            let exact = before.elapsed();
            let begin = Instant::now();
            let (method, fast) =
                read_picture(&routes, &source, at, &index).await.unwrap();
            let indexed = begin.elapsed();
            eprintln!(
                "{name} pass={pass} exact={exact:?} indexed={indexed:?} at={at} method={method:?} bytes={}/{}",
                frame.len(),
                fast.len()
            );
        }
        assert_eq!(routes.conversions(), 0);
    }
}
