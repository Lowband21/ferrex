//! Candidate recurring openings and endings. A match requires two different
//! companion episodes, close agreement on the boundaries, and an independent
//! picture check. Never write a play, a marker or source material here.
use super::signatures::{PICTURE_BYTES, Picture, SOUND_BYTES, SOUND_MS, Sound};
use crate::tools::{Tools, VIDEO_CONTAINERS};
use std::{
    collections::HashMap, fs::File, ops::Range, process::Stdio, time::Duration,
};
use tokio::process::Command;

const WINDOW: u64 = 240_000;
const TICK: u64 = SOUND_MS as u64;
const BLOCK: usize = 500 / SOUND_MS;
const EDGE: u64 = 800;
const MAX_EDITS: usize = 6;

/// Every source is an already authorized, checked handle.
#[derive(Debug)]
pub struct Episode {
    pub file: File,
    pub duration_ms: u64,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Proposal {
    pub opening: Option<Range<u64>>,
    pub ending: Option<Range<u64>>,
}

fn decoder(tools: &Tools, file: &File, start: u64) -> Option<Command> {
    let mut cmd = tools.ffmpeg();
    Tools::in_background(&mut cmd);
    cmd.stdin(Stdio::from(file.try_clone().ok()?)).args([
        "-nostdin",
        "-nostats",
        "-v",
        "error",
        "-xerror",
        "-threads",
        "2",
        "-filter_threads",
        "1",
        "-max_alloc",
        "67108864",
        "-max_pixels",
        "16777216",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        VIDEO_CONTAINERS,
        "-ss",
        &format!("{}.{:03}", start / 1000, start % 1000),
        "-i",
        "file:/proc/self/fd/0",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
    ]);
    Some(cmd)
}

async fn sound(tools: &Tools, file: &File, start: u64) -> Option<Vec<Sound>> {
    let mut cmd = decoder(tools, file, start)?;
    cmd.args([
        "-t",
        "240",
        "-map",
        "0:a:0",
        "-vn",
        "-sn",
        "-dn",
        "-ac",
        "1",
        "-af",
        "aresample=8000:async=1:first_pts=0",
        "-f",
        "s16le",
        "pipe:1",
    ]);
    let bytes = Tools::output(
        cmd,
        (WINDOW / TICK) as usize * SOUND_BYTES,
        Duration::from_secs(24),
    )
    .await
    .ok()?;
    Some(
        bytes
            .chunks_exact(SOUND_BYTES)
            .map(|frame| {
                Sound::read(frame.try_into().expect("whole sound frame"))
            })
            .collect(),
    )
}

async fn pictures(
    tools: &Tools,
    file: &File,
    start: u64,
) -> Option<Vec<Picture>> {
    let mut cmd = decoder(tools, file, start)?;
    cmd.args([
        "-t",
        "10",
        "-map",
        "0:V:0",
        "-an",
        "-sn",
        "-dn",
        "-vf",
        "fps=8,scale=32:24:flags=area,format=yuv420p",
        "-threads",
        "1",
        "-f",
        "rawvideo",
        "pipe:1",
    ]);
    let bytes = Tools::output(cmd, 81 * PICTURE_BYTES, Duration::from_secs(24))
        .await
        .ok()?;
    let frames = bytes
        .chunks_exact(PICTURE_BYTES)
        .map(|frame| {
            Picture::read(frame.try_into().expect("whole picture frame"))
        })
        .collect::<Vec<_>>();
    (frames.len() == 80).then_some(frames)
}

// Short changing sound patterns vote for offsets. Exclude common landmarks
// (steady noise, silence, drone) and cap both buckets and candidate offsets.
fn keys(sound: &[Sound]) -> impl Iterator<Item = (usize, u32)> + '_ {
    sound.windows(21).enumerate().filter_map(|(i, s)| {
        let a = s[0].landmark()?;
        let b = s[10].landmark()?;
        let c = s[20].landmark()?;
        (a != b || b != c).then_some((i, (a << 14) + (b << 7) + c))
    })
}

fn offsets(a: &[Sound], b: &[Sound]) -> Vec<isize> {
    let mut index = HashMap::<u32, Vec<usize>>::new();
    for (i, key) in keys(a) {
        let positions = index.entry(key).or_default();
        if positions.len() <= 48 {
            positions.push(i);
        }
    }
    let mut votes = vec![0u32; a.len() + b.len() + 1];
    for (j, key) in keys(b) {
        if let Some(hits) = index.get(&key).filter(|hits| hits.len() <= 48) {
            for &i in hits {
                votes[a.len() + j - i] += 1;
            }
        }
    }
    let mut sorted = votes
        .into_iter()
        .enumerate()
        .filter_map(|(n, count)| {
            (count >= 32).then_some((count, n as isize - a.len() as isize))
        })
        .collect::<Vec<_>>();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    let mut result = vec![];
    let peak = sorted.first().map_or(0, |v| v.0);
    for (votes, delta) in sorted {
        // A regular pulse can leave a few shifted echoes hundreds of
        // frames away from the one unambiguous alignment. Only compare
        // offsets with material support relative to the strongest vote.
        // Two plausible offsets or disjoint runs still reject the pair.
        if votes * 10 < peak {
            break;
        }
        if !result.iter().any(|d: &isize| d.abs_diff(delta) < 3) {
            result.push(delta);
            if result.len() == 6 {
                break;
            }
        }
    }
    result
}

fn runs(
    a: &[Sound],
    b: &[Sound],
    delta: isize,
) -> Vec<(Range<u64>, Range<u64>)> {
    let (left, right) = ((-delta).max(0) as usize, delta.max(0) as usize);
    let n = (a.len() - left).min(b.len() - right);
    let mut matches = Vec::new();
    let mut begin = None;
    let mut varied = 0;
    let mut matching = 0;
    let mut last = 0;
    for block in (0..n / BLOCK).chain(std::iter::once(n / BLOCK)) {
        let at = block * BLOCK;
        let mut agree = 0;
        let mut changes = 0;
        if at + BLOCK <= n {
            for i in at..at + BLOCK {
                let s = a[left + i];
                let j = right + i;
                if s.audible()
                    && b[j.saturating_sub(1)..(j + 2).min(b.len())]
                        .iter()
                        .any(|v| v.audible() && s.distance(v) <= 38)
                {
                    agree += 1;
                    if s.distance(&a[left + at + (i + 11) % BLOCK]) > 48 {
                        changes += 1;
                    }
                }
            }
        }
        if agree * 4 >= 3 * BLOCK {
            begin.get_or_insert(at);
            varied += changes;
            matching += BLOCK;
            last = at + BLOCK;
        } else if (at + BLOCK > n || at >= last + BLOCK)
            && let Some(first) = begin.take()
        {
            let span = last - first;
            let ms = span as u64 * TICK;
            // Do not infer a start or end where the analysis window cuts
            // through an ongoing match. A genuine file edge is handled
            // separately when the absolute clock is known.
            if (40_000..=145_000).contains(&ms)
                && matching * 10 >= span * 9
                && varied * 10 >= span
            {
                let range = |origin: usize| {
                    (origin + first) as u64 * TICK
                        ..(origin + last) as u64 * TICK
                };
                matches.push((range(left), range(right)));
            }
            varied = 0;
            matching = 0;
        }
    }
    matches
}

type Pair = (Range<u64>, Range<u64>);

pub(super) fn aligned(a: &[Sound], b: &[Sound]) -> Option<Pair> {
    let mut winner: Option<Pair> = None;
    for offset in offsets(a, b) {
        for (x, y) in runs(a, b, offset) {
            if let Some((i, j)) = &winner {
                if !close(i, &x) || !close(j, &y) {
                    return None;
                }
            } else {
                winner = Some((x, y));
            }
        }
    }
    winner
}

pub(super) fn close(a: &Range<u64>, b: &Range<u64>) -> bool {
    a.start.abs_diff(b.start) <= 1_500 && a.end.abs_diff(b.end) <= 1_500
}

fn looks_same(a: &[Picture], b: &[Picture]) -> bool {
    if a.len() != 80 || b.len() != 80 {
        return false;
    }
    let matches = a
        .iter()
        .enumerate()
        .filter(|(i, frame)| {
            let start = i.saturating_sub(5);
            let end = (*i + 6).min(b.len());
            frame.textured()
                && b[start..end].iter().any(|other| {
                    other.textured() && frame.distance(other) <= 15
                })
        })
        .count();
    let cuts = |p: &[Picture]| {
        p.iter()
            .zip(p.iter().skip(6))
            .filter(|(x, y)| x.distance(y) > 18)
            .count()
    };
    matches >= 46 && cuts(a) >= 9 && cuts(b) >= 9
}

fn consensus(edges: &[(usize, Range<u64>)]) -> Option<Range<u64>> {
    let (_, first) = edges.first()?;
    if edges.len() < 2 || edges.iter().any(|(_, r)| !close(first, r)) {
        return None;
    }
    // Use the common interior. Keep a guard band on both edges.
    Some(
        edges.iter().map(|(_, r)| r.start).max()? + EDGE
            ..edges.iter().map(|(_, r)| r.end).min()? - EDGE,
    )
}

fn candidates(
    samples: &[Vec<Sound>],
    ending: bool,
) -> Vec<Vec<(usize, Range<u64>)>> {
    let mut edges = vec![vec![]; samples.len()];
    for (i, a) in samples.iter().enumerate() {
        for (j, b) in samples.iter().enumerate().skip(i + 1) {
            if let Some((x, y)) = aligned(a, b) {
                let bounded = |r: &Range<u64>, n: usize| {
                    if ending {
                        r.start > 1_000
                    } else {
                        r.end + 1_000 < n as u64 * TICK
                    }
                };
                if bounded(&x, a.len()) && bounded(&y, b.len()) {
                    edges[i].push((j, x));
                    edges[j].push((i, y));
                }
            }
        }
    }
    edges
}

/// Bounded per review. No cross-request cache, file paths, network, writes,
/// or unreviewed skips. Two matching neighbours must agree on the pictures
/// as well as the sound. A different theme can form its own group.
pub async fn propose(tools: &Tools, episodes: &[Episode]) -> Vec<Proposal> {
    if !(3..=MAX_EDITS).contains(&episodes.len())
        || episodes
            .iter()
            .any(|e| !(600_000..=5_400_000).contains(&e.duration_ms))
    {
        return vec![];
    }
    let mut result = vec![Proposal::default(); episodes.len()];
    for ending in [false, true] {
        let from =
            |e: &Episode| if ending { e.duration_ms - WINDOW } else { 0 };
        let mut audio = vec![];
        for e in episodes {
            let samples =
                sound(tools, &e.file, from(e)).await.unwrap_or_default();
            audio.push(samples);
        }
        let Ok(edges) =
            tokio::task::spawn_blocking(move || candidates(&audio, ending))
                .await
        else {
            break;
        };
        let ranges: Vec<_> = edges.iter().map(|edge| consensus(edge)).collect();
        let mut frames = vec![];
        for (e, r) in episodes.iter().zip(&ranges) {
            let picture = if let Some(r) = r {
                let middle = from(e) + (r.start + r.end) / 2;
                pictures(tools, &e.file, middle - 5000)
                    .await
                    .unwrap_or_default()
            } else {
                vec![]
            };
            frames.push(picture);
        }
        for (i, range) in ranges.into_iter().enumerate() {
            let Some(r) = range else { continue };
            let witnesses = edges[i]
                .iter()
                .filter(|(j, _)| looks_same(&frames[i], &frames[*j]))
                .count();
            if witnesses < 2 {
                continue;
            }
            let origin = from(&episodes[i]);
            let start = origin + r.start;
            let end = origin + r.end;
            if end <= episodes[i].duration_ms && start < end {
                let marker = Some(start..end);
                if ending {
                    result[i].ending = marker;
                } else {
                    result[i].opening = marker;
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    // Artificial impulses with independently changing separation. No media
    // corpus, recorded sound, or encoded output is needed for this test.
    fn pulse_bytes(mut seed: u32) -> [u8; SOUND_BYTES] {
        let mut bytes = [0; SOUND_BYTES];
        let stride = (seed % 49 + 2) as usize;
        for i in (0..SOUND_BYTES / 2).step_by(stride) {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            bytes[2 * i..2 * i + 2]
                .copy_from_slice(&(seed as i16).to_le_bytes());
        }
        bytes
    }

    fn impulse(seed: u32) -> Sound {
        Sound::read(&pulse_bytes(seed))
    }

    fn recording(prefix: u32, count: u32) -> Vec<Sound> {
        let mut s = vec![Sound::default(); 12_000];
        for n in 0..count {
            s[(prefix + n) as usize] = impulse(n.wrapping_mul(123_457));
        }
        s
    }

    #[test]
    fn catalog_recurring_keeps_different_cold_opens_and_the_scene_after_credits()
     {
        let audio = vec![
            recording(0, 4500),
            recording(1723, 4500),
            recording(1040, 4500),
            recording(1800, 650),
        ];
        let edges = candidates(&audio, false);
        for (n, start) in [0, 34_460, 20_800].into_iter().enumerate() {
            let r = consensus(&edges[n]).expect("three independent witnesses");
            assert!(
                r.start >= start
                    && r.start <= start + 1_600
                    && r.end <= start + 90_000
            );
            assert!(r.end - r.start >= 86_000);
        }
        assert_eq!(consensus(&edges[3]), None);
        let endings = vec![
            recording(5354, 4500),
            recording(4217, 4500),
            recording(5456, 4500),
        ];
        let r = consensus(&candidates(&endings, true)[0]).unwrap();
        assert!(r.start > 107_080 && r.end < 197_080);
        assert!(consensus(&[(0, 0..60_000), (1, 0..58_000)]).is_none());
    }

    #[test]
    fn catalog_recurring_rejects_silence_drones_logos_and_static_signs() {
        for audio in [
            recording(100, 0),
            recording(100, 500),
            vec![impulse(44); 12_000],
        ] {
            assert!(aligned(&audio, &audio).is_none());
        }
        let frame = |i: usize| {
            Picture::read(&std::array::from_fn(|k| {
                if (k % 32 < 16) ^ (i % 20 < 10) {
                    180
                } else {
                    50
                }
            }))
        };
        let frames = vec![frame(0); 80];
        assert!(!looks_same(&frames, &frames));
        let motion = (0..80).map(frame).collect::<Vec<_>>();
        assert!(looks_same(&motion, &motion));
        assert!(!looks_same(&motion, &frames));
    }

    #[test]
    fn catalog_recurring_rejects_two_supported_alignments() {
        let both = |later: usize| {
            let mut clip = recording(300, 2600);
            for i in 0..2600 {
                clip[later + i] =
                    impulse((i as u32 + 3500).wrapping_mul(123_457));
            }
            clip
        };
        assert!(aligned(&both(6000), &both(8000)).is_none());
        assert!(aligned(&both(6000), &both(6000)).is_none());
    }

    /// Decode two distant windows in three fixtures through the same
    /// inherited handles as Review. Synthetic pulses and moving test cards.
    #[tokio::test]
    #[ignore = "exercises FFmpeg on three ten-minute test containers"]
    async fn catalog_recurring_checked_sources() {
        use std::io::{BufWriter, Write};
        let dir = tempfile::tempdir().unwrap();
        let mut episodes = vec![];
        let clocks = [(0usize, 511usize), (34, 492), (21, 498)];
        for (i, (intro, credits)) in clocks.iter().copied().enumerate() {
            let audio = dir.path().join("signal.pcm");
            let video = dir.path().join("test.yuv");
            let mut samples = BufWriter::new(File::create(&audio).unwrap());
            let mut frames = BufWriter::new(File::create(&video).unwrap());
            for tick in 0..600 * 50 {
                let section = [intro, credits].into_iter().find_map(|start| {
                    (start * 50..(start + 72) * 50)
                        .contains(&tick)
                        .then(|| tick - start * 50)
                });
                let pulse = section
                    .map(|n| pulse_bytes((n as u32).wrapping_mul(123_457)))
                    .unwrap_or([0; SOUND_BYTES]);
                samples.write_all(&pulse).unwrap();
            }
            for frame in 0..600 * 8 {
                let mut card = [128u8; PICTURE_BYTES];
                let second = frame / 8;
                let count = if second >= credits {
                    frame - credits * 8
                } else if second >= intro {
                    frame - intro * 8
                } else {
                    frame
                };
                for (pixel, y) in card[..768].iter_mut().enumerate() {
                    *y = if (pixel % 32 / 4 + pixel / 128 + count / 6) % 2 == 0
                    {
                        216
                    } else {
                        36
                    };
                }
                frames.write_all(&card).unwrap();
            }
            samples.flush().unwrap();
            frames.flush().unwrap();
            let movie = format!("{i}.mkv");
            let output = std::process::Command::new("ffmpeg")
                .current_dir(dir.path())
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "rawvideo",
                    "-pixel_format",
                    "yuv420p",
                    "-video_size",
                    "32x24",
                    "-framerate",
                    "8",
                    "-i",
                    "test.yuv",
                    "-f",
                    "s16le",
                    "-ar",
                    "8000",
                    "-ac",
                    "1",
                    "-i",
                    "signal.pcm",
                    "-c:v",
                    "ffv1",
                    "-g",
                    "8",
                    "-threads",
                    "1",
                    "-c:a",
                    "pcm_s16le",
                    &movie,
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            episodes.push(Episode {
                file: File::open(dir.path().join(&movie)).unwrap(),
                duration_ms: 600_000,
            });
            std::fs::remove_file(dir.path().join(&movie)).unwrap();
        }
        let matches =
            propose(&Tools::new("ffmpeg", "ffprobe"), &episodes).await;
        assert_eq!(matches.len(), 3);
        for (one, (intro, credits)) in matches.iter().zip(clocks) {
            for (range, offset) in
                [(&one.opening, intro), (&one.ending, credits)]
            {
                let start = offset as u64 * 1000;
                let range = range.as_ref().unwrap_or_else(|| {
                    panic!("missing segment at {start}: {one:?}")
                });
                assert!((start..start + 2_000).contains(&range.start));
                assert!((start + 70_000..=start + 72_000).contains(&range.end));
            }
        }
    }
}
