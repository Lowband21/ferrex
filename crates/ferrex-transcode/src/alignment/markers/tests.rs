use super::*;
use crate::tools::Tools;
use std::{fs::File, time::Duration};

/// Common releases carry reordered pictures, a fractional frame cadence,
/// AAC priming and containers which round track clocks differently. A
/// successful probe alone cannot establish that either edge decodes.
#[tokio::test]
async fn fractional_video_and_aac_produce_both_edges_in_mp4_and_matroska() {
    let tools = Tools::new("ffmpeg", "ffprobe");
    let dir = tempfile::tempdir().unwrap();
    let mp4 = dir.path().join("video.mp4");
    let mkv = dir.path().join("video.mkv");
    let mut encode = tools.ffmpeg();
    encode
        .args(["-v", "error", "-nostdin", "-xerror"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=96x72:r=24000/1001:d=122.57",
        ])
        .args(["-f", "lavfi", "-i", "sine=r=48000:d=122.57"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-g", "47"])
        .args(["-threads:v", "1", "-bf", "2", "-c:a", "aac"])
        .arg(&mp4);
    let limit = Duration::from_secs(45);
    Tools::output(encode, 4096, limit).await.unwrap();
    let mut remux = tools.ffmpeg();
    remux
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&mp4)
        .args(["-c", "copy"])
        .arg(&mkv);
    Tools::output(remux, 4096, limit).await.unwrap();

    for path in [mp4, mkv] {
        let file = File::open(&path).unwrap();
        let chapters = crate::inspect::chapters_from_handle(&tools, &file)
            .await
            .unwrap();
        assert!(chapters.is_empty());
        let facts = crate::inspect::from_handle(&tools, &file).await.unwrap();
        let duration = (facts.duration.unwrap() * 1000.).round() as u64;
        let analyzer = Analyzer::new(&tools, &file, duration).await.unwrap();
        let opening = analyzer.extract(Role::Opening).await;
        let ending = analyzer.analyze_ending().await;
        assert!(
            opening.is_ok() && ending.is_ok(),
            "{path:?} at {duration} ms, opening {:?}, ending {:?}",
            opening.err(),
            ending.as_ref().err()
        );
        let (tail, feature) = ending.unwrap();
        assert!(feature.is_some());
        assert!(tail.coverage.start.abs_diff(duration - duration / 3) < 50);
        assert!(tail.coverage.end.abs_diff(duration) < 100);
    }
}

#[test]
fn short_titles_and_variable_rate_landings_stay_in_bounds() {
    assert_eq!(window(180_000, Role::Opening, 240_000).unwrap(), 0..60_000);
    assert_eq!(
        window(180_000, Role::Ending, 240_000).unwrap(),
        120_000..180_000
    );
    assert!(window(u64::MAX, Role::Ending, 240_000).is_err());
    let times = [0, 790, 810, 900, 9_150, 9_201, 9_245, 9_300];
    assert_eq!(interior(&(0..10_000), &times, 0), Some(810..9_150));
    assert_eq!(interior(&(0..6_000), &times, 0), None);
}

/// Exercise the actual three pipes, a nonzero container origin, both edges,
/// and an unlinked verified descriptor. No private media or retained files.
#[tokio::test]
async fn checked_windows_preserve_the_clock_and_avoid_static_matches() {
    let tools = Tools::new("ffmpeg", "ffprobe");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("offset.mkv");
    let mut command = tools.ffmpeg();
    command
        .args(["-v", "error", "-nostdin", "-xerror"])
        .args(["-f", "lavfi", "-i", "testsrc2=s=96x72:r=10:d=126"])
        .args(["-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono:d=126"])
        .args(["-c:v", "ffv1", "-g", "10", "-threads:v", "1"])
        .args(["-c:a", "pcm_s16le", "-output_ts_offset", "5"])
        .arg(&path);
    Tools::output(command, 4096, Duration::from_secs(30))
        .await
        .unwrap();
    let file = File::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let analyzer = Analyzer::new(&tools, &file, 126_000).await.unwrap();
    let first = analyzer.extract(Role::Opening).await.unwrap();
    // A moving source exercises both scale branches. Its silent soundtrack
    // cannot establish recurrence. Count actual demux starts, not wall time.
    let (last, tail) = decode::PASSES
        .scope(std::cell::Cell::new(0), async {
            let last = analyzer.extract(Role::Ending).await.unwrap();
            let tail = analyzer.analyze_tail().await.unwrap();
            assert_eq!(decode::PASSES.with(std::cell::Cell::get), 2);
            (last, tail)
        })
        .await;
    let (combined, feature) = decode::PASSES
        .scope(std::cell::Cell::new(0), async {
            let pair = analyzer.analyze_ending().await.unwrap();
            assert_eq!(decode::PASSES.with(std::cell::Cell::get), 1);
            pair
        })
        .await;
    assert!(first.len() < 48_000 && last.len() < 48_000);
    assert!(
        feature.as_ref() == Some(&last),
        "native pictures and sound must agree"
    );
    assert_eq!(combined, tail);
    assert_eq!(
        match_theme(first.clone(), vec![first.clone(), last])
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        tail.tracks,
        Tracks {
            video: 0,
            audio: Some(1)
        }
    );
    assert_eq!(tail.coverage.start, 84_000);
    assert!(tail.coverage.end >= 125_900);
    assert!(tail.credits.is_empty() && tail.scenes.is_empty());
    let edge = audition(&tools, &file, 126_000, 93_050).await.unwrap();
    assert_eq!((edge.from_ms, edge.to_ms), (91_050, 95_050));
    assert!((2..=9).contains(&edge.frames.len()));
    assert!(edge.frames.iter().any(|(t, _)| *t == 93_000));
    assert!(edge.frames.iter().any(|(t, _)| *t == 93_100));
    assert!(
        edge.frames
            .iter()
            .all(|(_, bytes)| bytes.len() == 192 * 108 * 3)
    );
    assert_eq!(edge.audio.unwrap().len(), 64_044);
    assert!(matches!(
        audition(&tools, &file, 126_000, 126_001).await,
        Err(Error::Invalid)
    ));
    assert_eq!(
        match_theme(first[1..].to_vec(), vec![]).await,
        Err(Error::Invalid)
    );
}
