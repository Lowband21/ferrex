use super::*;
use crate::alignment::{
    markers::Tracks,
    signatures::{SOUND_BYTES, Sound},
};

fn black() -> [u8; BYTES] {
    let mut frame = [128; BYTES];
    frame[..W * H].fill(16);
    frame
}

fn lines(offset: usize, spacing: usize) -> [u8; BYTES] {
    let mut frame = black();
    for y in 0..H {
        if (y + offset) % spacing < 3 {
            for x in (48..144).step_by(3) {
                frame[y * W + x] = 185;
            }
        }
    }
    frame
}

fn picture(n: usize) -> [u8; BYTES] {
    let mut frame = black();
    frame[..W * H].fill(if n / 2 % 2 == 0 { 84 } else { 176 });
    frame
}

fn impulse(i: usize) -> Sound {
    let mut bytes = [0; SOUND_BYTES];
    for p in (0..SOUND_BYTES).step_by(if i % 2 == 0 { 2 } else { 38 }) {
        bytes[p + 1] = 40;
    }
    Sound::read(&bytes)
}

fn input() -> Input {
    Input {
        tracks: Tracks {
            video: 2,
            audio: Some(3),
        },
        language: None,
        single_mix: true,
        hdr: false,
    }
}

fn film() -> Frames<Description> {
    let times = (80_000..120_000).step_by(100).collect::<Vec<_>>();
    let video = (0..400)
        .map(|n| {
            describe(&match n {
                0..20 | 130..150 => picture(n),
                20..130 | 300..400 => lines(n, 12),
                150..210 => lines(0, 18),
                210..270 => lines(6, 18),
                _ => black(),
            })
        })
        .collect();
    let mut sound = vec![Sound::default(); 2_000];
    for (i, sample) in sound[1375..1450].iter_mut().enumerate() {
        *sample = impulse(i);
    }
    Frames {
        video,
        times,
        sound,
        audio_start: 80_000,
        video_end: 120_000,
    }
}

fn evaluate(data: &Frames<Description>) -> Tail {
    assess(&input(), data, 80_000..120_000, 120_000, &[]).unwrap()
}

#[test]
fn named_roll_protects_activity_before_first_lettering_without_a_new_scene() {
    let inspect = |data: &Frames<Description>, chapter: Range<u64>| {
        assess(
            &input(),
            data,
            80_000..120_000,
            120_000,
            std::slice::from_ref(&chapter),
        )
        .unwrap()
    };
    let mut data = film();
    let original = evaluate(&data);
    let protected = inspect(&data, 80_500..93_000);
    assert_eq!(protected.uncertain[0], 80_500..82_000);
    assert_eq!(protected.scenes, original.scenes);
    assert_eq!(protected.credits, original.credits);
    assert_eq!(inspect(&data, 82_000..93_000), original);

    // The label alone is insufficient. A distinct sound over black also
    // vetoes the route, even when there is no identifiable lettering.
    for frame in &mut data.video {
        *frame = describe(&black());
    }
    data.sound.fill(Sound::default());
    let blank = inspect(&data, 79_000..93_000);
    assert!(blank.uncertain.is_empty());
    for (i, sample) in data.sound[50..75].iter_mut().enumerate() {
        *sample = impulse(i);
    }
    let voice = inspect(&data, 79_000..93_000);
    assert_eq!(voice.uncertain.first(), Some(&(80_000..93_000)));
    assert!(voice.scenes.is_empty() && voice.credits.is_empty());
}

#[test]
fn scrolling_text_cards_a_silent_scene_and_a_voice_over_black() {
    let data = film();
    let tail = evaluate(&data);
    assert_eq!(tail.credits.len(), 3, "{tail:?}");
    assert_eq!(tail.credits[0].observed, 82_000..93_000);
    assert_eq!(tail.credits[1].observed, 95_000..107_000);
    assert_eq!(tail.credits[2].observed, 110_000..120_000);
    assert_eq!(tail.scenes, [93_000..95_000, 107_500..109_000]);
    assert_eq!(tail.uncertain, [107_000..107_500, 109_000..110_000]);
    for block in &tail.credits {
        let safe = block.safe.as_ref().unwrap();
        assert!(safe.start >= block.observed.start + 800);
        assert!(safe.end <= block.observed.end - 800);
    }
}

#[test]
fn even_a_single_foreground_frame_and_a_clock_gap_split_the_route() {
    let mut data = film();
    let mut inset = lines(76, 12);
    for y in 25..30 {
        inset[y * W + 2..y * W + 20].fill(142);
    }
    data.video[76] = describe(&inset);
    data.video.remove(350);
    data.times.remove(350);
    let result = evaluate(&data);
    for at in [87_600, 115_000] {
        assert!(result.uncertain.iter().any(|gap| gap.contains(&at)));
        assert!(
            !result
                .credits
                .iter()
                .any(|roll| roll.observed.contains(&at))
        );
        assert!(!result.scenes.iter().any(|scene| scene.contains(&at)));
    }
}

#[test]
fn audio_after_last_picture_is_retained_and_an_unchecked_mix_cannot_qualify() {
    let mut data = film();
    data.times.truncate(270);
    data.video.truncate(270);
    data.video_end = 107_000;
    let mut selected = input();
    selected.single_mix = false;
    let tail = assess(&selected, &data, 80_000..120_000, 120_000, &[]).unwrap();
    assert!(tail.scenes.contains(&(107_500..109_000)));
    assert!(tail.credits.iter().all(|credit| credit.safe.is_none()));
    assert_eq!(tail.coverage.end, 107_000);
    assert_eq!(tail.uncertain.last(), Some(&(107_000..120_000)));
}

#[test]
fn an_isolated_slate_a_subtitle_and_an_unchanged_drone_are_insufficient() {
    let mut data = film();
    for item in &mut data.video {
        *item = describe(&lines(0, 18));
    }
    assert!(evaluate(&data).credits.is_empty());
    let mut caption = lines(1, 12);
    caption[..W * (H - 15)].fill(16);
    assert!(describe(&caption).kind == Kind::Other);
    let mut data = film();
    data.sound.fill(impulse(0));
    let tail = evaluate(&data);
    assert_eq!(tail.credits.len(), 3);
    assert!(tail.credits.iter().all(|c| c.safe.is_none()));
}

#[test]
fn audio_over_the_roll_vetoes_only_that_stretch_and_is_not_a_destination() {
    let mut data = film();
    for (i, s) in data.sound[300..325].iter_mut().enumerate() {
        *s = impulse(i);
    }
    let tail = evaluate(&data);
    assert!(tail.uncertain.contains(&(86_000..86_500)));
    assert!(!tail.credits.iter().any(|c| c.observed.contains(&86_200)));
    assert!(!tail.scenes.iter().any(|c| c.contains(&86_200)));
}

/// Encode a short silent film from a procedural luma pattern. The demuxer
/// has no audio stream, and the two rolls must not swallow the moving tag.
#[tokio::test]
async fn two_rolls_and_a_silent_tag_survive_the_real_decoder() {
    use crate::alignment::markers::Analyzer;
    use std::time::Duration;
    let tools = Tools::new("ffmpeg", "ffprobe");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rolls.mkv");
    let mut command = tools.ffmpeg();
    let frames = "nullsrc=s=192x108:r=10:d=60,\
        geq=lum='if(between(N,500,519),84+92*mod(floor(N/2),2),\
        if(gte(N,420)*lt(mod(Y+N,12),3)*between(X,48,143)*eq(mod(X,3),0),185,16))':cb=128:cr=128";
    command
        .args(["-v", "error", "-nostdin", "-xerror", "-filter_threads", "1"])
        .args(["-f", "lavfi", "-i", frames, "-an"])
        .args(["-c:v", "ffv1", "-g", "10", "-threads:v", "1"])
        .arg(&path);
    Tools::output(command, 4096, Duration::from_secs(30))
        .await
        .unwrap();
    let input = File::open(path).unwrap();
    let analyzer = Analyzer::new(&tools, &input, 60_000).await.unwrap();
    let tail = analyzer.analyze_tail().await.unwrap();
    assert_eq!(tail.tracks.audio, None);
    assert_eq!(tail.credits.len(), 2);
    assert_eq!(tail.credits[0].observed, 42_000..50_000);
    assert_eq!(tail.credits[1].observed, 52_000..60_000);
    assert_eq!(tail.scenes, [50_000..52_000]);
    assert!(tail.credits.iter().all(|credit| credit.safe.is_some()));
}
