//! Positive evidence that an otherwise unidentified mix carries the program.
//! This only runs in background inspection. Samples stay on this server and
//! are discarded. A failed comparison never identifies commentary.

use crate::{
    plan::audio_role,
    tools::{Tools, VIDEO_CONTAINERS, local_file},
};
use ferrex_model::playback::facts::MediaFacts;
use ferrex_presentation::track_selection::{
    AudioTrackRole, normalize_language_tag,
};
use std::{fmt::Write, path::Path, time::Duration};

const RATE: usize = 4000;
const SECONDS: usize = 5;
const SAMPLES: usize = RATE * SECONDS;
const DEADLINE: Duration = Duration::from_secs(20);

/// Decode the reference once alongside up to three alternatives. Only look
/// at different layouts, in the same language, with a unique program default.
pub(super) fn candidates(facts: &MediaFacts) -> Option<Vec<u32>> {
    if !facts.duration.is_some_and(|d| d.is_finite() && d >= 60.0)
        || !matches!(facts.container.as_str(), "matroska" | "mp4")
    {
        return None;
    }
    let mut defaults = facts.audio.iter().filter(|t| t.label.default);
    let reference = defaults.next()?;
    if reference.channels == 0
        || defaults.next().is_some()
        || !matches!(
            audio_role(reference),
            AudioTrackRole::Main | AudioTrackRole::Unknown
        )
    {
        return None;
    }
    let language =
        normalize_language_tag(reference.label.language.as_deref()?)?;
    let mut tracks = vec![reference.index];
    for track in &facts.audio {
        if track.channels == 0
            || (track.channels > 2) == (reference.channels > 2)
            || track.index == reference.index
            || audio_role(track) != AudioTrackRole::Unknown
            || track
                .label
                .language
                .as_deref()
                .and_then(normalize_language_tag)
                .as_ref()
                != Some(&language)
        {
            continue;
        }
        tracks.push(track.index);
        if tracks.len() == 4 {
            break;
        }
    }
    (tracks.len() > 1).then_some(tracks)
}

pub(super) async fn compare(
    tools: &Tools,
    path: &Path,
    facts: &mut MediaFacts,
) {
    let Some(tracks) = candidates(facts) else {
        return;
    };
    let duration = facts.duration.unwrap_or_default();
    let work = async {
        // Seek into the body of the film, away from common titles and credits.
        // Every excerpt must agree. A single added voice can veto a match.
        let mut matching = tracks[1..].to_vec();
        for fraction in [0.17, 0.33, 0.51, 0.68, 0.83] {
            let start = duration * fraction - SECONDS as f64 / 2.0;
            let mut streams = vec![tracks[0]];
            streams.extend_from_slice(&matching);
            let bytes = excerpt(tools, path, &streams, start).await?;
            matching = tokio::task::spawn_blocking(move || {
                let count = streams.len();
                let samples = |channel: usize| {
                    bytes
                        .chunks_exact(2 * count)
                        .map(|frame| {
                            let i = 2 * channel;
                            f64::from(i16::from_le_bytes([
                                frame[i],
                                frame[i + 1],
                            ]))
                        })
                        .collect::<Vec<_>>()
                };
                let reference = samples(0);
                streams
                    .into_iter()
                    .enumerate()
                    .skip(1)
                    .filter_map(|(i, track)| {
                        same_mix(&reference, &samples(i)).then_some(track)
                    })
                    .collect()
            })
            .await
            .ok()?;
            if matching.is_empty() {
                break;
            }
        }
        Some(matching)
    };
    if let Ok(Some(matching)) = tokio::time::timeout(DEADLINE, work).await {
        for track in &mut facts.audio {
            track.matches_default = matching.contains(&track.index);
        }
    }
}

/// One seek and one bounded pipe per window. Assign each mono signal to a
/// specific channel so FFmpeg cannot combine them or choose their order.
async fn excerpt(
    tools: &Tools,
    path: &Path,
    streams: &[u32],
    start: f64,
) -> Option<Vec<u8>> {
    let (layout, map) = match streams.len() {
        2 => ("stereo", "0.0-FL|1.0-FR"),
        3 => ("3.0", "0.0-FL|1.0-FR|2.0-FC"),
        4 => ("quad", "0.0-FL|1.0-FR|2.0-BL|3.0-BR"),
        _ => return None,
    };
    let mut graph = String::new();
    for (n, stream) in streams.iter().enumerate() {
        write!(graph, "[0:{stream}]aformat=channel_layouts=mono,\
            aresample={RATE}:async=1:first_pts=0,highpass=f=120,lowpass=f=1300[a{n}];").ok()?;
    }
    for n in 0..streams.len() {
        write!(graph, "[a{n}]").ok()?;
    }
    write!(
        graph,
        "join=inputs={}:channel_layout={layout}:map={map}[out]",
        streams.len()
    )
    .ok()?;
    let mut command = tools.ffmpeg();
    Tools::in_background(&mut command);
    command
        .args(["-nostdin", "-v", "error", "-xerror"])
        .args(["-max_alloc", "67108864", "-protocol_whitelist", "file"])
        .args(["-format_whitelist", VIDEO_CONTAINERS])
        .args(["-threads", "1", "-filter_complex_threads", "1"])
        .args(["-probesize", "8388608", "-analyzeduration", "5000000"])
        .args([
            "-ss",
            &format!("{start:.3}"),
            "-t",
            &(SECONDS + 1).to_string(),
        ])
        .arg("-i")
        .arg(local_file(path))
        .args(["-vn", "-sn", "-dn", "-filter_complex", &graph])
        .args(["-map", "[out]", "-t", &SECONDS.to_string()])
        .args(["-c:a", "pcm_s16le", "-f", "s16le", "pipe:1"]);
    let limit = streams.len() * 2 * SAMPLES;
    let bytes = Tools::output(command, limit, DEADLINE).await.ok()?;
    (bytes.len() == limit).then_some(bytes)
}

/// Normalized waveform correlation tolerates gain and a small codec delay.
/// Test short intervals separately so loud shared effects cannot mask a
/// different voice in the quiet parts. Silence and steady tones prove little.
fn same_mix(a: &[f64], b: &[f64]) -> bool {
    const BLOCK: usize = RATE / 10;
    const LAG: usize = RATE / 25;
    // About -58 dBFS in signed 16-bit PCM. Ignore the noise floor only
    // when both tracks are quiet, so narration over silence still counts.
    const QUIET: f64 = 40.0 * 40.0 * BLOCK as f64;
    if a.len() != SAMPLES || b.len() != SAMPLES {
        return false;
    }
    // Skip the edges of a seek. Find one offset for the entire excerpt using
    // a sparse sample of the signal, then check every sample at that offset.
    let reference = &a[BLOCK..SAMPLES - BLOCK];
    let shifted = |start: usize| &b[start..start + reference.len()];
    let score = |start: usize| {
        let mut energy = 0.0;
        let mut dot = 0.0;
        for (&x, &y) in reference.iter().zip(shifted(start)).step_by(16) {
            energy += y * y;
            dot += x * y;
        }
        dot / f64::sqrt(energy.max(1.0))
    };
    let offset = (BLOCK - LAG..=BLOCK + LAG)
        .map(|i| (i, score(i)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(BLOCK, |(i, _)| i);
    let mut audible = 0;
    let mut total = 0.0;
    let mut quietest = f64::MAX;
    let mut loudest = 0.0_f64;
    let blocks = reference
        .chunks_exact(BLOCK)
        .zip(shifted(offset).chunks_exact(BLOCK));
    for (left, right) in blocks {
        let (mut aa, mut bb, mut ab) = (0.0_f64, 0.0_f64, 0.0);
        for (&x, &y) in left.iter().zip(right) {
            aa += x * x;
            bb += y * y;
            ab += x * y;
        }
        if aa.max(bb) < QUIET {
            continue;
        }
        let similarity = ab / (aa * bb).max(1.0).sqrt();
        if similarity < 0.90 {
            return false;
        }
        quietest = quietest.min(aa);
        loudest = loudest.max(aa);
        total += similarity;
        audible += 1;
    }
    // Require at least 1.2 seconds of changing audio and close agreement
    // on average, in addition to the individual veto for each 100 ms block.
    audible >= 12
        && loudest > quietest * 4.0
        && total >= 0.96 * f64::from(audible)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect::{Effort, inspect};
    use std::f64::consts::TAU;

    #[test]
    fn gain_and_delay_are_harmless_but_an_extra_voice_is_not() {
        let original: Vec<_> = (0..SAMPLES)
            .map(|n| {
                let t = n as f64 / RATE as f64;
                (TAU * t * (200.0 + t * 58.0)).sin()
                    * (2000.0 + 1500.0 * (TAU * t).sin())
            })
            .collect();
        let mut stereo = original.iter().map(|v| v * 0.45).collect::<Vec<_>>();
        stereo.rotate_right(37);
        assert!(same_mix(&original, &stereo));
        for (i, value) in stereo[RATE..RATE + RATE / 4].iter_mut().enumerate() {
            *value += 900.0 * (TAU * 720.0 * i as f64 / RATE as f64).sin();
        }
        assert!(!same_mix(&original, &stereo));
        assert!(!same_mix(&original, &original[1..]));
        let silence = vec![0.0; SAMPLES];
        assert!(!same_mix(&silence, &silence));
        assert!(!same_mix(&silence, &original));
        let tone: Vec<_> = (0..SAMPLES)
            .map(|n| (TAU * n as f64 / 8.0).sin() * 1000.0)
            .collect();
        assert!(!same_mix(&tone, &tone));
    }

    #[test]
    fn compare_only_ambiguous_alternates_of_one_ordinary_default() {
        let mut facts: MediaFacts = serde_json::from_value(serde_json::json!({
            "container": "mp4", "duration": 120.0, "video": [],
            "audio": [
                {"index": 4, "codec": "aac", "channels": 2, "sample_rate": 48000, "language": "eng", "default": true},
                {"index": 8, "codec": "ac3", "channels": 6, "sample_rate": 48000, "language": "en"}
            ]
        })).unwrap();
        assert_eq!(candidates(&facts), Some(vec![4, 8]));
        let mix = facts.audio[1].clone();
        for label in ["Main Audio", "Director Commentary", "Described Video"] {
            facts.audio[1].label.title = Some(label.to_owned());
            assert!(candidates(&facts).is_none());
        }
        facts.audio[1] = mix.clone();
        facts.audio[1].label.visual_impaired = true;
        assert!(candidates(&facts).is_none());
        facts.audio[1] = mix.clone();
        facts.audio[1].label.commentary = true;
        assert!(candidates(&facts).is_none());
        facts.audio[1] = mix.clone();
        facts.audio[1].label.default = true;
        assert!(candidates(&facts).is_none());
        facts.audio[1] = mix.clone();
        facts.audio[1].label.language = None;
        assert!(candidates(&facts).is_none());
        facts.audio[1] = mix;
        facts.audio[0].label.visual_impaired = true;
        assert!(candidates(&facts).is_none());
        facts.audio[0].label.visual_impaired = false;
        facts.audio[0].channels = 6;
        assert!(candidates(&facts).is_none());
        facts.audio[0].channels = 2;
        for duration in [None, Some(f64::NAN), Some(59.9)] {
            facts.duration = duration;
            assert!(candidates(&facts).is_none());
        }
        facts.duration = Some(120.0);
        facts.container = "mpegts".into();
        assert!(candidates(&facts).is_none());
    }

    #[tokio::test]
    async fn only_a_consistent_mix_is_confirmed_in_background() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mixes.mkv");
        let tools = Tools::new("ffmpeg", "ffprobe");
        let mut command = tools.ffmpeg();
        // The second stereo mix has a voice only in the middle window. A
        // third one is silent. The last two are marked special and ineligible
        // even though they contain the same samples as the reference.
        let graph = "[1:a]asplit=3[s][a][b];\
            [s]pan=5.1|FC=c0[surround];\
            [a]pan=stereo|FL=c0|FR=c0[stereo];\
            [b][2:a]amix=inputs=2,pan=stereo|FL=c0|FR=c0[extra]";
        command.args([
            "-v", "error", "-f", "lavfi", "-i", "color=s=64x64:r=2:d=75",
            "-f", "lavfi", "-i",
            "aevalsrc=0.2*(1+0.8*sin(2*PI*1.7*t))*sin(2*PI*(220+3*t)*t):s=16000:d=75",
            "-f", "lavfi", "-i",
            "aevalsrc=0.2*sin(2*PI*800*t)*between(t\\,38\\,39):s=16000:d=75",
            "-f", "lavfi", "-i", "anullsrc=r=16000:cl=stereo:d=75",
            "-filter_complex", graph, "-map", "0:v", "-map", "[surround]",
            "-map", "[stereo]", "-map", "[extra]", "-map", "3:a", "-map", "1:a", "-map", "1:a",
            "-c:v", "libx264", "-g", "4", "-c:a", "flac", "-c:a:1", "aac",
            "-b:a:1", "96k", "-metadata:s:a", "language=eng", "-disposition:a:0", "default",
            "-metadata:s:a:4", "title=Audio Description", "-disposition:a:5", "comment",
        ]).arg(&path);
        Tools::output(command, 1024, Duration::from_secs(30))
            .await
            .unwrap();
        let quick = inspect(&tools, &path, Effort::Quick).await.unwrap();
        assert!(!quick.complete_after_quick());
        assert!(quick.facts.audio.iter().all(|t| !t.matches_default));
        assert_eq!(candidates(&quick.facts), Some(vec![1, 2, 3, 4]));
        let mut restricted = quick.facts.clone();
        restricted.audio.drain(1..4);
        assert!(candidates(&restricted).is_none());
        let inspected = inspect(&tools, &path, Effort::Thorough).await.unwrap();
        let matches: Vec<_> = inspected
            .facts
            .audio
            .iter()
            .filter(|t| t.matches_default)
            .map(|t| t.index)
            .collect();
        assert_eq!(matches, [2]);
        let missing = directory.path().join("missing");
        let mut unknown = quick.facts;
        compare(&tools, &missing, &mut unknown).await;
        assert!(unknown.audio.iter().all(|t| !t.matches_default));
        unknown.audio[0].label.default = false;
        assert!(candidates(&unknown).is_none());
        unknown.audio[0].label.default = true;
        unknown.audio[0].label.language = Some("jpn".into());
        assert!(candidates(&unknown).is_none());
    }

    #[tokio::test]
    async fn a_stereo_default_can_also_confirm_its_discrete_surround_mix() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stereo-first.mp4");
        let tools = Tools::new("ffmpeg", "ffprobe");
        let mut command = tools.ffmpeg();
        // Independent left, right, center and rear content. Use the normal
        // stereo matrix and encode the two layouts separately.
        let source = "aevalsrc=0.04*sin(2*PI*331*t)|0.04*sin(2*PI*409*t)|\
            0.25*(1+0.8*sin(2*PI*2.1*t))*sin(2*PI*(180+3*t)*t)|0|\
            0.025*sin(2*PI*590*t)|0.025*sin(2*PI*641*t):c=5.1:s=48000:d=64";
        command.args([
            "-v", "error", "-f", "lavfi", "-i", "color=s=64x64:r=2:d=64",
            "-f", "lavfi", "-i", source,
            "-filter_complex", "[1:a]asplit[two][six];[two]aformat=channel_layouts=stereo[stereo]",
            "-map", "0:v", "-map", "[stereo]", "-map", "[six]",
            "-c:v", "libx264", "-g", "4", "-c:a", "aac", "-b:a:0", "160k", "-b:a:1", "384k",
            "-metadata:s:a", "language=eng", "-disposition:a:0", "default", "-disposition:a:1", "0",
        ]).arg(&path);
        Tools::output(command, 1024, Duration::from_secs(30))
            .await
            .unwrap();
        let inspected = inspect(&tools, &path, Effort::Thorough).await.unwrap();
        assert!(!inspected.facts.audio[0].matches_default);
        assert!(inspected.facts.audio[1].matches_default);
    }
}
