//! Establishing everything playback planning needs to know about a file.

mod mixes;

use crate::{
    codec_string,
    input::{Input, Reader},
    keyframes::{KeyPoint, KeyframeIndex},
    matroska::{self, Matroska, TrackKind},
    mp4,
    probe::{Probe, add_hdr_metadata, check_dolby_vision},
    read_at::up_to,
    tools::{ToolError, Tools},
};
use ferrex_model::playback::facts::{
    MediaFacts, SubtitleTrack, Transfer, VideoTrack,
};
#[cfg(target_os = "linux")]
use std::fs::File;
use std::{
    io,
    path::Path,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncBufReadExt, BufReader};

/// Private, transient evidence for the background indexer. Times are relative
/// to the presentation origin. Never put chapter names in playback facts.
#[derive(Clone, PartialEq, Eq)]
pub struct Chapter {
    pub start_ms: u64,
    pub end_ms: u64,
    pub title: String,
}

impl std::fmt::Debug for Chapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chapter")
            .field("start_ms", &self.start_ms)
            .field("end_ms", &self.end_ms)
            .finish_non_exhaustive()
    }
}

/// A borrowed container chapter before presentation-clock conversion.
/// Its title is deliberately absent from Debug, playback facts and logs.
pub struct ChapterTicks<'a> {
    pub start: i64,
    pub end: i64,
    pub numerator: u32,
    pub denominator: u32,
    pub title: &'a str,
}

impl std::fmt::Debug for ChapterTicks<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChapterTicks")
            .field("start", &self.start)
            .field("end", &self.end)
            .field("numerator", &self.numerator)
            .field("denominator", &self.denominator)
            .finish_non_exhaustive()
    }
}

pub(crate) const MAX_TITLE: usize = 512;

/// Both the open FFmpeg header and FFprobe must make the identical decision.
/// Reject the entire table on malformed entries. Omitting even one chapter
/// could turn an intervening scene into an apparent final credit roll.
pub fn chapters_from_ticks<'a>(
    origin_us: Option<i64>,
    entries: impl ExactSizeIterator<Item = Option<ChapterTicks<'a>>>,
) -> Option<Vec<Chapter>> {
    const MAX_CHAPTERS: usize = 512;
    const MAX_TITLE_BYTES: usize = 64 << 10;
    if entries.len() > MAX_CHAPTERS {
        return None;
    }
    let mut chapters = Vec::with_capacity(entries.len());
    let mut bytes = 0;
    let mut previous_end = 0;
    for entry in entries {
        let entry = entry?;
        let origin = i128::from(origin_us?);
        let num = i128::from(entry.numerator);
        let den = i128::from(entry.denominator);
        if num == 0 || den == 0 || entry.title.len() > MAX_TITLE {
            return None;
        }
        let millis = |ticks: i64| {
            let us = i128::from(ticks) * num * 1_000_000 - origin * den;
            (us >= 0)
                .then(|| (us + den * 500) / (den * 1000))
                .and_then(|ms| u64::try_from(ms).ok())
        };
        let start_ms = millis(entry.start)?;
        let end_ms = millis(entry.end)?;
        bytes += entry.title.len();
        if bytes > MAX_TITLE_BYTES
            || start_ms < previous_end
            || start_ms >= end_ms
            || end_ms > crate::editing::MAX_SOURCE_MS
        {
            return None;
        }
        previous_end = end_ms;
        chapters.push(Chapter {
            start_ms,
            end_ms,
            title: entry.title.to_owned(),
        });
    }
    Some(chapters)
}

/// Only cache chapter evidence on a known presentation clock, including
/// explicit empty lists. An overlong final entry makes the table unusable.
pub fn chapter_duration_ms(
    duration: Option<f64>,
    chapters: &[Chapter],
) -> Option<u64> {
    let millis = (duration? * 1000.).round();
    if !(1.0..=crate::editing::MAX_SOURCE_MS as f64).contains(&millis) {
        return None;
    }
    let millis = millis as u64;
    chapters
        .last()
        .is_none_or(|last| last.end_ms <= millis)
        .then_some(millis)
}

/// Raised when inspection records something new. Files inspected by an older
/// version are inspected again in the background.
/// Optional mix matches use a targeted refresh in migration 133. Other
/// version 2 inspections and their keyframes remain valid.
pub const FACTS_VERSION: i32 = 2;

/// How long to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effort {
    /// Someone is waiting to watch: headers and the file's own index only.
    Quick,
    /// Nobody is waiting. Formats without an index are read to the end.
    Thorough,
}

/// Identifies the version of a file that was inspected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    pub modified_ms: i64,
}

impl Stamp {
    pub async fn of(path: &Path) -> Result<Self, InspectError> {
        let metadata = tokio::fs::metadata(path).await?;
        Self::from_metadata(&metadata)
    }

    /// Use the same filesystem observation as the caller's revision checks.
    pub fn from_metadata(
        metadata: &std::fs::Metadata,
    ) -> Result<Self, InspectError> {
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(InspectError::NotVideo);
        }
        let modified = metadata.modified()?;
        let modified_ms = match modified.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_millis()),
            Err(before) => i64::try_from(before.duration().as_millis())
                .map(std::ops::Neg::neg),
        };
        Ok(Self {
            size: metadata.len(),
            modified_ms: modified_ms.unwrap_or(0),
        })
    }

    pub fn modified(self) -> SystemTime {
        let distance = Duration::from_millis(self.modified_ms.unsigned_abs());
        if self.modified_ms < 0 {
            UNIX_EPOCH - distance
        } else {
            UNIX_EPOCH + distance
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Inspection {
    pub stamp: Stamp,
    pub facts: MediaFacts,
    /// Of the main picture. `None` when the file has no index and nobody has
    /// read it to the end yet.
    pub keyframes: Option<KeyframeIndex>,
}

impl Inspection {
    /// A quick inspection skips audio decoding even for an indexed file.
    /// Leave eligible files for the background worker to finish.
    pub fn complete_after_quick(&self) -> bool {
        self.keyframes.is_some() && mixes::candidates(&self.facts).is_none()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InspectError {
    /// The file or the disk it is on is not there.
    #[error("the file is not available: {0}")]
    Unavailable(#[from] io::Error),
    #[error("the file has no moving picture")]
    NotVideo,
    #[error("the file changed while it was being read")]
    Changed,
    #[error(transparent)]
    Tool(#[from] ToolError),
}

const QUICK: Duration = Duration::from_secs(20);
const PATIENT: Duration = Duration::from_secs(120);
/// Long enough for 100 GB from a slow network disk.
const WHOLE_FILE: Duration = Duration::from_secs(90 * 60);

/// Read a checked descriptor for a freshly encoded stream. No neighbouring
/// paths are inspected. No copied track needs a precomputed keyframe index.
#[cfg(target_os = "linux")]
pub async fn from_handle(
    tools: &Tools,
    file: &File,
) -> Result<MediaFacts, InspectError> {
    let input = file.try_clone()?;
    crate::probe::inherited_video(tools, input, QUICK)
        .await?
        .ok_or(InspectError::NotVideo)
}

/// Explicit backfill of an already authorized descriptor. Only ask for the
/// chapter table and clock. Never attempt a keyframe scan on this route.
#[cfg(target_os = "linux")]
pub async fn chapters_from_handle(
    tools: &Tools,
    file: &File,
) -> Result<Vec<Chapter>, InspectError> {
    Ok(
        crate::probe::inherited_chapters(tools, file.try_clone()?, QUICK)
            .await?,
    )
}

/// For an already scheduled background inspection. `Some([])` is a complete
/// negative observation. `None` means the table was unavailable or invalid.
/// A missing result must never trigger a Thorough pass just for chapters.
pub async fn inspect_with_chapters(
    tools: &Tools,
    path: &Path,
) -> Result<(Inspection, Option<Vec<Chapter>>), InspectError> {
    inspect_inner(tools, &path.into(), Effort::Thorough, true).await
}

/// Inspects one file. Only background inspection may sample audio with FFmpeg.
pub async fn inspect(
    tools: &Tools,
    path: &Path,
    effort: Effort,
) -> Result<Inspection, InspectError> {
    Ok(inspect_inner(tools, &path.into(), effort, false).await?.0)
}

/// Inspects a film that may be somewhere else, for someone who waits to watch
/// it. Nobody reads all of such a film only to learn more about it.
pub async fn inspect_input(
    tools: &Tools,
    film: &Input,
) -> Result<Inspection, InspectError> {
    Ok(inspect_inner(tools, film, Effort::Quick, false).await?.0)
}

async fn inspect_inner(
    tools: &Tools,
    film: &Input,
    effort: Effort,
    chapters: bool,
) -> Result<(Inspection, Option<Vec<Chapter>>), InspectError> {
    let probe = Probe {
        tools,
        film,
        timeout: match effort {
            Effort::Quick => QUICK,
            Effort::Thorough => PATIENT,
        },
        background: effort == Effort::Thorough,
    };
    let stamp = film.stamp().await?;
    let mut report = if chapters {
        probe.streams_with_chapters().await?
    } else {
        probe.streams().await?
    };
    let chapters = report.take_chapters();
    let mut facts = report.facts().ok_or(InspectError::NotVideo)?;
    let mut keyframes;
    (facts, keyframes) = structure(film.clone(), facts).await?;

    let main = facts.main_video().map(|track| track.index);
    for track in &mut facts.video {
        if Some(track.index) == main && has_hdr_metadata(track) {
            // An unreadable first picture costs details, not playback.
            match probe.first_picture(track.index).await {
                Ok(Some(data)) => {
                    add_hdr_metadata(track, &data);
                    check_dolby_vision(track, &data);
                }
                Ok(None) => {}
                Err(error) => tracing::debug!(%error, "no HDR side data"),
            }
        }
    }
    if let (Effort::Thorough, Some(track)) = (effort, facts.main_video()) {
        let copyable =
            matches!(track.codec.as_str(), "h264" | "hevc" | "av1" | "vp9");
        // A recording that was cut off does not even say how long it is.
        if facts.duration.is_none() || keyframes.is_none() && copyable {
            match read_to_the_end(&probe, track.index).await {
                Ok(Some((found, end))) => {
                    keyframes = keyframes.or(found);
                    let length = end - facts.start;
                    facts.duration =
                        facts.duration.or((length > 0.0).then_some(length));
                }
                Ok(None) => {}
                Err(error) => tracing::info!(%error, "no keyframes found"),
            }
        }
    }
    if effort == Effort::Thorough {
        mixes::compare(tools, film.path(), &mut facts).await;
    }
    if film.stamp().await? != stamp {
        return Err(InspectError::Changed);
    }
    Ok((
        Inspection {
            stamp,
            facts,
            keyframes,
        },
        chapters,
    ))
}

fn has_hdr_metadata(track: &VideoTrack) -> bool {
    track.transfer == Transfer::Pq || track.dolby_vision.is_some()
}

/// What the container itself says beyond FFprobe's report.
async fn structure(
    film: Input,
    mut facts: MediaFacts,
) -> Result<(MediaFacts, Option<KeyframeIndex>), InspectError> {
    let read = move || {
        let file = film.open()?;
        let mut keyframes = None;
        match facts.container.as_str() {
            "matroska" => match read_matroska(&file, &mut facts) {
                Ok(index) => keyframes = index,
                Err(error) => tracing::debug!(%error, "no Matroska index"),
            },
            "mp4" => match mp4::tracks(&file) {
                Ok(tracks) => keyframes = read_mp4(tracks, &mut facts),
                Err(error) => tracing::debug!(%error, "no MP4 index"),
            },
            "mpegts" if has_timestamped_packets(&file)? => {
                facts.container = "m2ts".into();
            }
            _ => {}
        }
        Ok((facts, keyframes))
    };
    tokio::task::spawn_blocking(read)
        .await
        .map_err(io::Error::other)?
}

fn read_matroska(
    file: &Reader,
    facts: &mut MediaFacts,
) -> Result<Option<KeyframeIndex>, matroska::MatroskaError> {
    let structure = Matroska::open(file)?;
    for track in &mut facts.video {
        if let Some(entry) = structure.stream(track.index)
            && entry.kind == TrackKind::Video
        {
            use_config(track, &entry.private);
        }
    }
    let index = structure.index(file)?;
    let is_indexed = |track: &SubtitleTrack| {
        structure.stream(track.index).is_some_and(|entry| {
            entry.kind == TrackKind::Subtitle
                && entry.compression != matroska::Compression::Unsupported
                && index.iter().any(|line| line.track == entry.number)
                && index
                    .iter()
                    .filter(|line| line.track == entry.number)
                    .all(|line| line.relative.is_some())
        })
    };
    for track in &mut facts.subtitles {
        track.indexed = is_indexed(track);
    }
    let keyframes = facts
        .main_video()
        .and_then(|track| structure.stream(track.index))
        .and_then(|entry| matroska::keyframes(&index, entry.number));
    // FFmpeg writes when the film ends on the file's own clock, others write
    // how long it is. Theirs can be over before the last keyframe. A moment
    // more or less does not matter.
    if let Some(length) = &mut facts.duration
        && facts.start >= 1.0
        && keyframes
            .as_ref()
            .is_none_or(|index| index.last_ms() as f64 <= *length * 1000.0)
    {
        *length -= facts.start;
    }
    Ok(keyframes)
}

fn read_mp4(
    mut tracks: Vec<mp4::Mp4Track>,
    facts: &mut MediaFacts,
) -> Option<KeyframeIndex> {
    for track in &mut facts.video {
        if let Some(entry) = tracks.get(track.index as usize)
            && &entry.handler == b"vide"
        {
            use_config(track, &entry.config);
        }
    }
    // Every sample's position is in the header, whatever it holds.
    for track in &mut facts.subtitles {
        track.indexed = tracks.get(track.index as usize).is_some_and(|entry| {
            mp4::TEXT_ENTRIES.contains(&&entry.sample_entry)
        });
    }
    let main = facts.main_video()?.index as usize;
    tracks.get_mut(main)?.keyframes.take()
}

fn use_config(track: &mut VideoTrack, config: &[u8]) {
    if let Some(name) = codec_string::from_config(&track.codec, config) {
        track.codec_string = Some(name);
    }
}

/// Blu-ray streams put four bytes in front of every packet, which most
/// players of ordinary transport streams cannot skip.
fn has_timestamped_packets(file: &Reader) -> io::Result<bool> {
    let start = up_to(file, 0, 192 * 4)?;
    Ok(start.len() >= 192 * 3
        && start.iter().skip(4).step_by(192).all(|byte| *byte == 0x47)
        && !start.iter().step_by(188).all(|byte| *byte == 0x47))
}

/// Lists keyframes by reading every packet. Also the time of the last
/// picture, in seconds.
async fn read_to_the_end(
    probe: &Probe<'_>,
    stream: u32,
) -> Result<Option<(Option<KeyframeIndex>, f64)>, ToolError> {
    let mut command = probe.command();
    command
        .args(["-select_streams", &stream.to_string()])
        .args(["-show_entries", "packet=pts_time,pos,flags"])
        .args(["-of", "compact=p=0"]);
    probe.film.name_to(&mut command);
    let mut child = command
        .stdout(Stdio::piped())
        .spawn()
        .map_err(ToolError::Start)?;
    let mut lines =
        BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let read = async {
        let mut points: Vec<KeyPoint> = Vec::new();
        let mut end = 0.0;
        while let Some(line) = lines.next_line().await? {
            let Some((time, keyframe)) = packet(&line) else {
                continue;
            };
            end = f64::max(end, time);
            if let Some(point) = keyframe
                // The index keeps no more than this either.
                && points
                    .last()
                    .is_none_or(|last| point.time_ms.abs_diff(last.time_ms) >= 1000)
            {
                points.push(point);
            }
        }
        Ok::<_, io::Error>((points, end, child.wait().await?))
    };
    let (points, end, status) = tokio::time::timeout(WHOLE_FILE, read)
        .await
        .map_err(|_| ToolError::TimedOut)?
        .map_err(ToolError::Start)?;
    if !status.success() {
        return Ok(None);
    }
    Ok(Some((KeyframeIndex::new(points), end)))
}

/// The time in `pts_time=1.500000|pos=564|flags=K__`, and the keyframe if it
/// is one.
fn packet(line: &str) -> Option<(f64, Option<KeyPoint>)> {
    let field = |name: &str| {
        line.trim()
            .split('|')
            .find_map(|field| field.strip_prefix(name)?.strip_prefix('='))
    };
    let time: f64 = field("pts_time")?.parse().ok()?;
    if !time.is_finite() || time < 0.0 {
        return None;
    }
    let point = || KeyPoint {
        time_ms: (time * 1000.0) as u64,
        offset_kib: field("pos")
            .and_then(|position| position.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024,
    };
    Some((time, field("flags")?.contains('K').then(point)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Remote, tests::Elsewhere};
    use ferrex_model::playback::facts::Chroma;
    use std::path::PathBuf;

    fn tools() -> Tools {
        Tools::new("ffmpeg", "ffprobe")
    }

    /// Twelve seconds of moving picture with a tone and one subtitle track.
    async fn film(directory: &Path, name: &str, options: &[&str]) -> PathBuf {
        let subtitles = directory.join("lines.srt");
        std::fs::write(
            &subtitles,
            "1\n00:00:01,000 --> 00:00:02,000\nFirst\n\n2\n00:00:07,500 --> 00:00:09,000\nSecond\n",
        )
        .unwrap();
        let path = directory.join(name);
        let mut arguments: Vec<std::ffi::OsString> = [
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25:duration=12",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=12",
            "-i",
        ]
        .map(Into::into)
        .to_vec();
        arguments.push(subtitles.into());
        arguments.extend(options.iter().map(Into::into));
        arguments.push(path.clone().into());
        let mut command = tools().ffmpeg();
        command.args(arguments);
        Tools::output(command, 1 << 20, Duration::from_secs(60))
            .await
            .unwrap();
        path
    }

    const VIDEO: &[&str] = &[
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-profile:v",
        "high",
        "-bf",
        "2",
        "-g",
        "50",
        "-sc_threshold",
        "0",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
    ];

    fn times(inspection: &Inspection) -> Vec<u64> {
        inspection
            .keyframes
            .as_ref()
            .expect("an index")
            .points()
            .iter()
            .map(|point| point.time_ms)
            .collect()
    }

    #[test]
    fn header_chapters_need_a_complete_table_and_a_usable_runtime() {
        let tick = || {
            Some(ChapterTicks {
                start: 45_000,
                end: 135_000,
                numerator: 1,
                denominator: 90_000,
                title: "A",
            })
        };
        let one =
            chapters_from_ticks(Some(500_000), [tick()].into_iter()).unwrap();
        assert_eq!(one[0].start_ms, 0);
        assert_eq!(one[0].end_ms, 1000);
        assert_eq!(chapter_duration_ms(Some(0.99), &one), None);
        assert_eq!(chapter_duration_ms(Some(1.), &one), Some(1000));
        assert_eq!(chapter_duration_ms(Some(1.), &[]), Some(1000));
        assert_eq!(chapter_duration_ms(None, &[]), None);
        assert_eq!(chapter_duration_ms(Some(f64::NAN), &[]), None);
        assert_eq!(chapters_from_ticks(None, [tick()].into_iter()), None);
        assert_eq!(
            chapters_from_ticks(Some(0), [tick(), None].into_iter()),
            None
        );
        assert_eq!(chapters_from_ticks(None, [].into_iter()), Some(vec![]));
        assert_eq!(
            chapters_from_ticks(Some(0), (0..513).map(|_| tick())),
            None
        );
    }

    #[tokio::test]
    async fn background_chapters_preserve_the_foreground_report() {
        let directory = tempfile::tempdir().unwrap();
        let raw = film(directory.path(), "plain.mkv", VIDEO).await;
        let (_, empty) = inspect_with_chapters(&tools(), &raw).await.unwrap();
        assert_eq!(empty, Some(vec![]));
        let metadata = directory.path().join("table.txt");
        std::fs::write(
            &metadata,
            ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=8000\ntitle=Main\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=8000\nEND=12000\ntitle=End Credits\n",
        ).unwrap();
        let path = directory.path().join("chapters.mkv");
        let mut command = tools().ffmpeg();
        command
            .args(["-v", "error", "-i"])
            .arg(&raw)
            .args(["-f", "ffmetadata", "-i"])
            .arg(&metadata)
            .args(["-map", "0", "-map_chapters", "1", "-c", "copy"])
            .arg(&path);
        Tools::output(command, 4096, QUICK).await.unwrap();
        let quick = inspect(&tools(), &path, Effort::Quick).await.unwrap();
        let (background, entries) =
            inspect_with_chapters(&tools(), &path).await.unwrap();
        assert_eq!(quick, background);
        let rows = entries.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].title, "End Credits");
        assert_eq!(rows[1].start_ms, 8000);
        assert_eq!(rows[1].end_ms, 12000);
        #[cfg(target_os = "linux")]
        {
            let input = File::open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            let checked = chapters_from_handle(&tools(), &input).await.unwrap();
            assert_eq!(checked, rows);
        }
    }

    #[tokio::test]
    async fn a_film_that_is_elsewhere_is_understood_as_well() {
        let directory = tempfile::tempdir().unwrap();
        for (name, extra) in [
            ("film.mkv", &["-map", "2:s", "-c:s", "srt"][..]),
            ("film.mp4", &["-map", "2:s", "-c:s", "mov_text"][..]),
        ] {
            let path =
                film(directory.path(), name, &[VIDEO, extra].concat()).await;
            let here = inspect(&tools(), &path, Effort::Quick).await.unwrap();
            let (film, elsewhere) = Elsewhere::of(&path);
            let there = inspect_input(&tools(), &film).await.unwrap();
            assert_eq!(there.facts, here.facts, "{name}");
            assert_eq!(times(&there), times(&here), "{name}");
            assert_eq!(there.stamp, elsewhere.stamp());
            elsewhere
                .gone
                .store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(inspect_input(&tools(), &film).await.is_err());
        }
    }

    /// The containers disagree about edit lists, reordering and time scales.
    /// Whatever they do, the index must match what FFmpeg will deliver.
    #[tokio::test]
    async fn every_container_gives_the_same_entry_points() {
        let directory = tempfile::tempdir().unwrap();
        let expected = [0, 2000, 4000, 6000, 8000, 10_000];
        for (name, extra, container) in [
            ("film.mkv", &["-map", "2:s", "-c:s", "srt"][..], "matroska"),
            ("late.mkv", &["-output_ts_offset", "5"][..], "matroska"),
            ("film.mp4", &["-map", "2:s", "-c:s", "mov_text"][..], "mp4"),
            ("fast.mp4", &["-movflags", "faststart"][..], "mp4"),
        ] {
            let path =
                film(directory.path(), name, &[VIDEO, extra].concat()).await;
            let found = inspect(&tools(), &path, Effort::Quick).await.unwrap();
            assert_eq!(found.facts.container, container, "{name}");
            let start = (found.facts.start * 1000.0) as u64;
            assert_eq!(start, if name == "late.mkv" { 5000 } else { 0 });
            assert_eq!(times(&found), expected.map(|time| start + time));
            let video = found.facts.main_video().unwrap();
            assert_eq!((video.width, video.height), (320, 180));
            assert_eq!((video.bit_depth, video.chroma), (8, Chroma::C420));
            assert!(
                video
                    .codec_string
                    .as_deref()
                    .unwrap()
                    .starts_with("avc1.64"),
                "{name}: {:?}",
                video.codec_string
            );
            assert!((found.facts.duration.unwrap() - 12.0).abs() < 0.2);
            assert_eq!(found.facts.main_audio().unwrap().codec, "aac");
            assert!(found.facts.subtitles.iter().all(|track| track.indexed));
        }
    }

    #[tokio::test]
    async fn a_file_without_an_index_is_read_only_when_nobody_waits() {
        let directory = tempfile::tempdir().unwrap();
        for (name, format, container) in [
            ("film.ts", &["-f", "mpegts"][..], "mpegts"),
            (
                "film.m2ts",
                &["-f", "mpegts", "-mpegts_m2ts_mode", "1"][..],
                "m2ts",
            ),
        ] {
            let path =
                film(directory.path(), name, &[VIDEO, format].concat()).await;
            let quick = inspect(&tools(), &path, Effort::Quick).await.unwrap();
            assert_eq!(quick.facts.container, container);
            assert_eq!(quick.keyframes, None);
            let found =
                inspect(&tools(), &path, Effort::Thorough).await.unwrap();
            let start = (found.facts.start * 1000.0) as u64;
            let relative: Vec<_> = times(&found)
                .iter()
                .map(|time| (time - start) / 1000)
                .collect();
            assert_eq!(relative, [0, 2, 4, 6, 8, 10], "{name}");
        }
    }

    #[tokio::test]
    async fn a_recording_that_was_cut_off_is_read_for_its_length() {
        let directory = tempfile::tempdir().unwrap();
        let cut_off = [VIDEO, &["-live", "1"]].concat();
        let path = film(directory.path(), "live.mkv", &cut_off).await;
        let quick = inspect(&tools(), &path, Effort::Quick).await.unwrap();
        assert_eq!((quick.facts.duration, &quick.keyframes), (None, &None));
        let found = inspect(&tools(), &path, Effort::Thorough).await.unwrap();
        assert!((found.facts.duration.unwrap() - 12.0).abs() < 0.1);
        assert_eq!(times(&found), [0, 2000, 4000, 6000, 8000, 10_000]);
    }

    #[tokio::test]
    async fn unusable_files_are_told_apart_from_missing_ones() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.mkv");
        assert!(matches!(
            inspect(&tools(), &missing, Effort::Quick).await,
            Err(InspectError::Unavailable(_))
        ));
        let empty = directory.path().join("empty.mkv");
        std::fs::write(&empty, b"").unwrap();
        assert!(matches!(
            inspect(&tools(), &empty, Effort::Quick).await,
            Err(InspectError::NotVideo)
        ));
        let text = directory.path().join("text.mkv");
        std::fs::write(&text, b"this is not a film").unwrap();
        assert!(matches!(
            inspect(&tools(), &text, Effort::Quick).await,
            Err(InspectError::Tool(ToolError::Failed(_)))
        ));
        let sound = film(
            directory.path(),
            "sound.mka",
            &["-map", "1:a", "-c:a", "aac"],
        )
        .await;
        assert!(matches!(
            inspect(&tools(), &sound, Effort::Quick).await,
            Err(InspectError::NotVideo)
        ));
    }

    #[test]
    fn stamps_survive_dates_before_1970() {
        let stamp = Stamp {
            size: 1,
            modified_ms: -1500,
        };
        assert_eq!(stamp.modified(), UNIX_EPOCH - Duration::from_millis(1500));
    }

    #[tokio::test]
    async fn an_existing_file_observation_gives_the_same_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("film");
        std::fs::write(&path, b"version").unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        assert_eq!(
            Stamp::from_metadata(&metadata).unwrap(),
            Stamp::of(&path).await.unwrap()
        );
        assert!(matches!(
            Stamp::from_metadata(&std::fs::metadata(dir.path()).unwrap()),
            Err(InspectError::NotVideo)
        ));
    }
}
