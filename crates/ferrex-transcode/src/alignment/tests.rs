use super::*;
use crate::{inspect::Stamp, tools::Tools};
use std::path::Path;

fn routes() -> Routes {
    Routes::new(Tools::new("ffmpeg", "ffprobe"))
}

fn interval(start_ms: u64, end_ms: u64) -> Interval {
    Interval { start_ms, end_ms }
}

async fn make(
    routes: &Routes,
    file: &Path,
    input: Option<&Source>,
    args: &[&str],
) -> Source {
    let mut command = routes.tools().ffmpeg();
    command.args(["-v", "error", "-xerror", "-n"]);
    if let Some(input) = input {
        command.arg("-i").arg(&input.path);
    }
    command
        .args(args)
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads:v", "2"])
        .args(["-c:a", "pcm_s16le", "-preset", "veryfast"])
        .arg(file);
    Tools::output(command, 4096, Duration::from_secs(30))
        .await
        .unwrap();
    Source::new(file.to_owned(), Stamp::of(file).await.unwrap())
}

async fn movie(routes: &Routes, dir: &Path) -> Source {
    // A continuously moving, non-repeating texture and a rising test tone.
    let video = "nullsrc=s=128x96:r=25:d=14,\
        geq=lum='112+45*sin(0.083*X+1.21*T)+42*cos(0.11*Y+2.3*T)\
        +24*sin(0.05*X+0.18*Y+T*T*0.24)':\
        cb='128+40*sin(1.7*T)':cr='128+35*cos(2.6*T)'";
    let sound = "aevalsrc='0.35*sin(2*PI*(300*t+26*t*t))':s=48000:d=14";
    make(
        routes,
        &dir.join("original.mkv"),
        None,
        &[
            "-f", "lavfi", "-i", video, "-f", "lavfi", "-i", sound, "-crf",
            "16", "-g", "50",
        ],
    )
    .await
}

async fn splice(
    routes: &Routes,
    dir: &Path,
    original: &Source,
    first_end: u32,
    second_start: u32,
    second_end: u32,
) -> Source {
    let graph = format!(
        "[0:v]split=2[x][y];[0:a]asplit=2[p][q];\
         [x]trim=end={first_end},setpts=PTS-STARTPTS[v0];\
         [y]trim=start={second_start}:end={second_end},setpts=PTS-STARTPTS[v1];\
         [p]atrim=end={first_end},asetpts=PTS-STARTPTS[a0];\
         [q]atrim=start={second_start}:end={second_end},asetpts=PTS-STARTPTS[a1];\
         [v0][a0][v1][a1]concat=n=2:v=1:a=1[film][a];\
         [film]scale=192:144,pad=192:192:0:24[v]"
    );
    make(
        routes,
        &dir.join("alternate.mkv"),
        Some(original),
        &[
            "-filter_complex",
            &graph,
            "-map",
            "[v]",
            "-map",
            "[a]",
            "-output_ts_offset",
            "7.750",
            "-crf",
            "20",
        ],
    )
    .await
}

fn close(result: Projection, start: u64, end: u64) {
    assert!(
        result.start_ms.is_some_and(|ms| ms.abs_diff(start) <= 40),
        "{result:?}"
    );
    assert!(
        result.end_ms.is_some_and(|ms| ms.abs_diff(end) <= 40),
        "{result:?}"
    );
}

#[tokio::test]
async fn local_matches_survive_letterboxing_a_new_clock_and_a_deleted_scene() {
    let dir = tempfile::tempdir().unwrap();
    let routes = routes();
    let source = movie(&routes, dir.path()).await;
    let other = splice(&routes, dir.path(), &source, 5, 7, 14).await;
    let requested = [
        interval(8000, 12000),
        interval(500, 4500),
        interval(3500, 9000),
        interval(5500, 6500),
    ];
    let mapped = project(&routes, &source, &other, &requested).await.unwrap();
    assert_eq!(mapped.len(), 4);
    close(mapped[0], 6000, 10000);
    close(mapped[1], 500, 4500);
    assert_eq!(mapped[0].status, Status::Matched);
    assert_eq!(mapped[1].status, Status::Matched);
    assert_eq!(mapped[2], Projection::GAP);
    assert_eq!(mapped[3], Projection::GAP);
    assert_eq!(routes.conversions(), 0);
}

#[tokio::test]
async fn identical_repeated_scene_has_no_automatic_choice() {
    let dir = tempfile::tempdir().unwrap();
    let routes = routes();
    let source = movie(&routes, dir.path()).await;
    let other = splice(&routes, dir.path(), &source, 6, 0, 6).await;
    let mapped = project(&routes, &source, &other, &[interval(1000, 5000)])
        .await
        .unwrap();
    assert_eq!(mapped, vec![Projection::AMBIGUOUS]);
}

#[tokio::test]
async fn every_native_picture_is_checked_even_when_audio_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    let routes = routes();
    let source = movie(&routes, dir.path()).await;
    let other = make(
        &routes,
        &dir.path().join("red.mkv"),
        Some(&source),
        &["-vf", "drawbox=color=red:t=fill:enable='eq(n,151)'", "-an"],
    )
    .await;
    let requested = [interval(1000, 4500), interval(4500, 8500)];
    let mapped = project(&routes, &source, &other, &requested).await.unwrap();
    close(mapped[0], 1000, 4500);
    assert_eq!(mapped[0].status, Status::VisualOnly);
    assert_eq!(mapped[1], Projection::GAP);
}

#[tokio::test]
async fn different_projection_speed_is_measured_from_the_frames() {
    let dir = tempfile::tempdir().unwrap();
    let routes = routes();
    let source = movie(&routes, dir.path()).await;
    let other = make(
        &routes,
        &dir.path().join("slow.mkv"),
        Some(&source),
        &[
            "-vf",
            "settb=AVTB,setpts=PTS*25/24",
            "-r",
            "24",
            "-af",
            "asetrate=46080,aresample=48000",
        ],
    )
    .await;
    let mapped = project(&routes, &source, &other, &[interval(2000, 11000)])
        .await
        .unwrap();
    close(mapped[0], 2083, 11458);
}

#[tokio::test]
async fn invalid_busy_and_changed_sources_do_not_start_a_comparison() {
    let routes = routes();
    let source = Source::new("private".into(), Stamp::default());
    assert!(!format!("{source:?}").contains("private"));
    let run = async |spans: &[Interval]| {
        project(&routes, &source, &source, spans).await
    };
    assert_eq!(run(&[]).await, Err(Error::Invalid));
    let valid = interval(0, 2000);
    assert_eq!(run(&[valid; MAX_INTERVALS + 1]).await, Err(Error::Invalid));
    assert_eq!(run(&[interval(1, 1)]).await, Err(Error::Invalid));
    let guard = routes.begin_alignment().unwrap();
    assert_eq!(run(&[valid]).await, Err(Error::Busy));
    drop(guard);
    assert_eq!(run(&[valid]).await, Err(Error::Changed));
    assert!(routes.begin_alignment().is_some());
}

#[test]
fn a_motionless_card_is_insufficient_even_with_one_apparent_offset() {
    use super::{
        scan::{Film, Frame},
        signatures::{PICTURE_BYTES, Picture},
        timeline::Timeline,
    };
    let mut pixels = [128; PICTURE_BYTES];
    for row in pixels[..32 * 24].chunks_exact_mut(32) {
        row[..16].fill(32);
        row[16..].fill(210);
    }
    let picture = Picture::read(&pixels);
    assert!(picture.textured());
    let film = || Film {
        frames: (0..100)
            .map(|n| Frame {
                at: 40 * n,
                picture,
            })
            .collect(),
        sound: vec![],
        duration_ms: 4000,
    };
    let map = Timeline::new(film(), film());
    assert_eq!(map.project(interval(0, 4000)), Projection::AMBIGUOUS);
}

#[tokio::test]
async fn new_audio_over_a_silent_scene_prevents_audio_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let routes = routes();
    let complete = movie(&routes, dir.path()).await;
    let partly_silent = make(
        &routes,
        &dir.path().join("interrupted.mkv"),
        Some(&complete),
        &["-af", "volume=0:enable='gte(t,4)*lt(t,8)'"],
    )
    .await;
    let proposals = project(
        &routes,
        &partly_silent,
        &complete,
        &[interval(1000, 11000), interval(8500, 12500)],
    )
    .await
    .unwrap();
    close(proposals[0], 1000, 11000);
    assert_eq!(proposals[0].status, Status::VisualOnly);
    assert_eq!(proposals[1].status, Status::Matched);
}
