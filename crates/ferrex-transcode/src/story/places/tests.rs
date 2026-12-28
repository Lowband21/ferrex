use super::*;
use crate::inspect::{Effort, Stamp, inspect};
use std::path::Path;

fn routes() -> Routes {
    Routes::new(Tools::new("ffmpeg", "ffprobe"))
}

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
async fn movie(routes: &Routes, path: &Path) -> Source {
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
        .args(["-g", "100", "-sc_threshold", "0", "-bf", "3"])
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
    let routes = routes();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("film.mkv");
    let source = movie(&routes, &path).await;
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
}

#[tokio::test]
async fn a_rotated_film_fits_the_same_viewport_and_conversion_limit() {
    use ferrex_model::playback::plan::Quality;
    let routes = routes();
    let dir = tempfile::tempdir().unwrap();
    let source = movie(&routes, &dir.path().join("film.mkv")).await;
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
