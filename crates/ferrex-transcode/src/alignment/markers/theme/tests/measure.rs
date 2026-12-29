//! Repeatable synthetic cost check. Fixture generation is outside the
//! measured region. Run measure_marker_analysis with --ignored --nocapture.
use super::{SOUND_BYTES, pulse_bytes};
use crate::{
    alignment::markers::{Analyzer, Role, match_theme, transfer_theme},
    tools::Tools,
};
use std::{
    fs::File,
    io::{BufWriter, Seek, Write},
    process::Stdio,
    time::{Duration, Instant},
};

async fn episode(tools: &Tools, offset_ms: u32) -> File {
    let mut audio = BufWriter::new(tempfile::tempfile().unwrap());
    let first = offset_ms / 20;
    for tick in 0..13_500u32 {
        let at = tick % 9_000;
        let pcm = if (first..first + 2_750).contains(&at) {
            pulse_bytes((at - first).wrapping_mul(123_457))
        } else {
            [0; SOUND_BYTES]
        };
        audio.write_all(&pcm).unwrap();
    }
    let mut input = audio.into_inner().unwrap();
    input.rewind().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("episode.mkv");
    let mut make = tools.ffmpeg();
    make.stdin(Stdio::from(input))
        .args(["-nostdin","-v","error","-xerror","-filter_threads","1"])
        .args(["-f","lavfi","-i","nullsrc=s=32x24:r=24:d=270,\
            geq=lum='36+182*mod(floor(X/4)+floor(Y/4)+floor(N/12),2)':cb=128:cr=128"])
        .args(["-f","s16le","-ar","8000","-ac","1","-i","pipe:0"])
        .args(["-vf","scale=640:360:flags=neighbor,setsar=1","-c:v","libx264"])
        .args(["-preset","ultrafast","-tune","zerolatency","-g","48","-threads:v","2"])
        .args(["-c:a","pcm_s16le"]).arg(&path);
    Tools::output(make, 4096, Duration::from_secs(60))
        .await
        .unwrap();
    File::open(path).unwrap()
}

#[tokio::test]
#[ignore = "cost measurement, synthetic 270 s H.264/PCM episodes"]
async fn measure_marker_analysis() {
    const REPEATS: u128 = 5;
    let tools = Tools::new("ffmpeg", "ffprobe");
    let mut cuts = Vec::new();
    for offset in [7_000, 17_000, 10_000] {
        let file = episode(&tools, offset).await;
        let start = Instant::now();
        let scan = Analyzer::new(&tools, &file, 270_000).await.unwrap();
        let header = start.elapsed();
        let opening = scan.extract(Role::Opening).await.unwrap();
        let opening_at = start.elapsed();
        let (_, ending) = scan.analyze_ending().await.unwrap();
        let total = start.elapsed();
        let ending = ending.unwrap();
        eprintln!(
            "synthetic 640x360p24 offset_ms={offset} input_bytes={} header_ms={} \
            opening_ms={} combined_tail_ms={} total_ms={} opening_bytes={} ending_bytes={}",
            file.metadata().unwrap().len(),
            header.as_millis(),
            (opening_at - header).as_millis(),
            (total - opening_at).as_millis(),
            total.as_millis(),
            opening.len(),
            ending.len()
        );
        if cuts.is_empty() {
            let start = Instant::now();
            let separate = scan.extract(Role::Ending).await.unwrap();
            scan.analyze_tail().await.unwrap();
            eprintln!(
                "same_cut_separate_tail_ms={}",
                start.elapsed().as_millis()
            );
            assert!(separate == ending, "shared demux changed the signature");
        }
        cuts.push([opening, ending]);
    }
    // Every temporary input and descriptor has now gone away.
    let start = Instant::now();
    for _ in 0..REPEATS {
        for role in [0, 1] {
            let peers = vec![cuts[1][role].clone(), cuts[2][role].clone()];
            let matched = match_theme(cuts[0][role].clone(), peers)
                .await
                .unwrap()
                .unwrap();
            assert!(matched.safe.is_some());
        }
    }
    let both_us = start.elapsed().as_micros() / REPEATS;
    let start = Instant::now();
    for _ in 0..REPEATS {
        let placed = transfer_theme(
            cuts[0][0].clone(),
            cuts[1][0].clone(),
            17_000..72_000,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(placed.safe.is_some());
    }
    eprintln!(
        "cache_only repeats={REPEATS} both_roles_mean_us={both_us} approved_mean_us={}",
        start.elapsed().as_micros() / REPEATS
    );
}
