//! What FFmpeg is asked to do for one track.

use super::grid::Grid;
use crate::{
    hardware::{Route, burn, colours},
    input::Input,
    keyframes::KeyframeIndex,
    plan::{AudioCodec, AudioTarget, VideoTarget},
    subtitles::Pictures,
    tools::{Features, Tools, local_file},
};
use ferrex_model::playback::facts::{AudioTrack, VideoTrack};
use std::path::Path;
use tokio::process::Command;

/// Added to every time in a stream. Pictures are decoded a little before they
/// are shown, and a stream cannot express a time before zero.
pub(crate) const HEAD_START_MS: u64 = 10_000;

/// Copied pictures are decoded this much earlier while FFmpeg handles them,
/// and the cutter takes it back. After a seek FFmpeg has to guess the first
/// decoding times. Where a guess came after the time a picture is shown at,
/// it would change that instead.
pub(crate) const DECODE_LEAD_MS: u64 = 1_000;

/// One track of a stream and how it is made.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Work {
    CopyPicture {
        track: VideoTrack,
        /// Leave out Dolby Vision's second layer, which is no use without a
        /// decoder for it.
        base_layer: bool,
    },
    EncodePicture {
        track: VideoTrack,
        target: VideoTarget,
        route: Route,
    },
    CopySound {
        track: AudioTrack,
    },
    EncodeSound {
        track: AudioTrack,
        target: AudioTarget,
    },
}

impl Work {
    pub(crate) fn is_picture(&self) -> bool {
        matches!(self, Self::CopyPicture { .. } | Self::EncodePicture { .. })
    }

    /// Ticks per second in what FFmpeg writes.
    pub(crate) fn time_scale(&self) -> u32 {
        match self {
            Self::CopyPicture { .. } | Self::EncodePicture { .. } => {
                PICTURE_SCALE
            }
            Self::CopySound { track } => track.sample_rate,
            Self::EncodeSound { .. } => SOUND_RATE,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Script {
    Embedded(usize),
    Ass,
    Timed,
}

pub(crate) struct Job<'a> {
    pub tools: &'a Tools,
    pub features: &'a Features,
    pub film: &'a Input,
    pub inherited: bool,
    pub script: Option<Script>,
    pub container: &'a str,
    /// When the file's own clock starts, in seconds.
    pub start: f64,
    /// Counted from the start of the film, like the grid.
    pub keyframes: Option<&'a KeyframeIndex>,
    pub grid: &'a Grid,
    pub work: &'a Work,
    /// Subtitles to draw into the picture, once they were found.
    pub words: Option<&'a Pictures>,
}

const PICTURE_SCALE: u32 = 90_000;
pub(super) const SOUND_RATE: u32 = 48_000;

/// A picture this much before the start of a piece belongs to it: the times a
/// file gives were rounded. One value for where a run starts and for where an
/// encoder starts afresh, so that both choose the same picture.
const EARLY: f64 = 0.003;

/// Pieces one run of an encoder covers. It is told all of its keyframes at
/// once, and Linux limits the length of an argument.
const SPAN: usize = 4_000;

/// Seconds further back to look, one try after the other, when a run found no
/// picture where it was to start.
const FURTHER_BACK: [f64; 4] = [0.0, 2.0, 10.0, 60.0];

/// Seconds before a run to read a file of subtitles from, for the words that
/// are on the screen when it starts.
const WORDS_LAST: f64 = 10.0;

impl Job<'_> {
    /// Where to start reading for piece `first`, in seconds from the start of
    /// the film: the best guess, and then places further back. Words that are
    /// on the screen `since` an earlier time have to be read too.
    pub(crate) fn places(&self, first: usize, since: Option<u64>) -> Vec<f64> {
        let edge_ms = self.grid.start_ms(first);
        let edge_ms = since.map_or(edge_ms, |since| since.min(edge_ms));
        let edge = edge_ms as f64 / 1000.0;
        // Transport and program streams have no index. FFmpeg searches them
        // for a time, and ends up somewhere before it.
        let searched = matches!(self.container, "mpegts" | "m2ts" | "mpeg");
        if !self.work.is_picture() {
            // Files store sound a little away from the picture it belongs to.
            let margin = if searched { 2.0 } else { 0.5 };
            return vec![(edge - margin).max(0.0)];
        }
        let known = self.keyframes.map(|index| {
            let before = index.last_before(edge_ms + 10);
            before.map_or(0.0, |time| time as f64 / 1000.0)
        });
        let mut places = Vec::new();
        for back in FURTHER_BACK {
            let from = match known {
                // The film's start needs no seek, which some damaged files
                // refuse.
                Some(key) if key <= 0.0 => 0.0,
                Some(key) if searched => key - 1.0 - back,
                // Just after it, because a seek goes back to the last
                // keyframe before its target. In most formats FFmpeg first
                // moves the target back by 3/23 s.
                Some(key) if back == 0.0 => {
                    key + if self.container == "mp4" {
                        0.005
                    } else {
                        0.136
                    }
                }
                Some(key) => key - back,
                None => edge - 1.0 - back,
            };
            places.push(from.max(0.0));
        }
        places.dedup();
        places
    }

    /// How long after the start of piece `first` its first picture may come,
    /// in milliseconds, before the run must have missed one. `None` when that
    /// cannot be told: some films show one picture for seconds.
    pub(crate) fn slack_ms(&self, first: usize) -> Option<u64> {
        if first == 0 || !self.work.is_picture() {
            return None;
        }
        let edge = self.grid.start_ms(first);
        match self.keyframes {
            Some(index) => index
                .last_before(edge + 10)
                .is_some_and(|time| time + 10 >= edge)
                .then_some(100),
            None => Some(250),
        }
    }

    /// The piece at which a run from `first` has to hand over to another one.
    pub(crate) fn end(&self, first: usize) -> usize {
        match self.work {
            Work::EncodePicture { .. } => {
                self.grid.len().min(first.saturating_add(SPAN))
            }
            _ => self.grid.len(),
        }
    }

    /// Makes everything from piece `first` on, reading from `place`.
    pub(crate) fn command(&self, first: usize, place: f64) -> Command {
        let mut command = self.film.ffmpeg(self.tools);
        command.args(["-v", "error", "-protocol_whitelist", "file,pipe"]);
        if self.inherited {
            command.args([
                "-nostdin",
                "-format_whitelist",
                crate::tools::VIDEO_CONTAINERS,
            ]);
        }
        // Times stay those of the file, whatever point a run starts from.
        command.arg("-copyts");
        let edge = self.grid.start_ms(first) as f64 / 1000.0 + self.start;
        match self.work {
            Work::CopyPicture { track, base_layer } => {
                self.open(&mut command, &[], place);
                command.args(["-map", &format!("0:{}", track.index)]);
                command.args(["-c", "copy"]);
                // Both have to be named, or one expression sets both.
                let mut filter =
                    format!("setts=pts=PTS:dts=DTS-{DECODE_LEAD_MS}/1000/TB");
                if *base_layer {
                    filter.insert_str(0, "filter_units=remove_types=62-63,");
                } else {
                    // Lets FFmpeg say that this is Dolby Vision.
                    command.args(["-strict", "unofficial"]);
                }
                command.args(["-bsf:v", &filter]);
                command.args(["-tag:v", picture_tag(track, *base_layer)]);
            }
            Work::EncodePicture {
                track,
                target,
                route,
            } => {
                let recipe = route.recipe(self.features, track, target);
                let mut input = recipe.input;
                let mut words = None;
                if let Some(one) = self.words {
                    let size = one.screen.map(|(width, height)| {
                        let size = format!("{width}x{height}");
                        ["-canvas_size:s".to_owned(), size]
                    });
                    let size = size.into_iter().flatten();
                    match one.file() {
                        None => input.extend(size),
                        Some(path) => words = Some((path, size)),
                    }
                }
                self.open(&mut command, &input, place);
                let number = usize::from(words.is_some());
                if let Some((path, size)) = words {
                    let from = edge - self.start - WORDS_LAST;
                    command.args(["-protocol_whitelist", "file,pipe"]);
                    command.args(size);
                    if from > 0.0 {
                        command.args(["-noaccurate_seek", "-seek_timestamp"]);
                        command.args(["1", "-ss", &format!("{from:.3}")]);
                    }
                    // Its times count from the start of the film.
                    let start = format!("{:.6}", self.start);
                    command.args(["-itsoffset", &start]);
                    command.arg("-i").arg(local_file(path));
                }
                let film_has = track.frames_per_second().unwrap_or(0.0);
                let fewer = target.frame_rate;
                let fewer = fewer.filter(|one| one.value() < film_has * 0.9);
                let fewer =
                    fewer.map(|one| format!("fps={}/{},", one.0, one.1));
                // Both `trim` and the encoder would round times to a unit of
                // their own, which can be as long as a picture.
                let filter = format!(
                    "{}settb=AVTB,trim=start={:.4},{}{}",
                    fewer.unwrap_or_default(),
                    edge - EARLY,
                    colours::complete(track),
                    recipe.filter
                );
                let film = format!("0:{}", track.index);
                let last = recipe.last.as_deref();
                if let Some(one) = self.words {
                    let graph = burn::graph(
                        (&film, &filter),
                        (
                            &format!("{number}:{}", one.stream),
                            one.gain(track.transfer, target.transfer),
                        ),
                        (track, target),
                        last,
                    );
                    command.args(["-filter_complex", &graph]);
                    command.args(["-map", "[picture]"]);
                } else {
                    // Only generated filenames and a numeric embedded
                    // ordinal may enter the filter, after hardware download.
                    let draw = self.script.map(|which| match which {
                        Script::Embedded(index) => format!(
                            "subtitles=filename=/proc/self/fd/0:si={index}"
                        ),
                        Script::Ass => String::from("ass=filename=words.ass"),
                        Script::Timed => {
                            String::from("subtitles=filename=words.srt")
                        }
                    });
                    let filters =
                        [Some(filter.as_str()), draw.as_deref(), last];
                    let filters = filters.into_iter().flatten();
                    let filters = filters.collect::<Vec<_>>().join(",");
                    command.args(["-map", &film, "-vf", &filters]);
                }
                command.args(["-enc_time_base", "demux"]);
                command.args(&recipe.output);
                if let Some(times) = self.edges_after(first) {
                    command.args(["-force_key_frames", &times]);
                }
            }
            Work::CopySound { track } => {
                self.open(&mut command, &[], place);
                command.args(["-map", &format!("0:{}", track.index)]);
                command.args(["-c", "copy", "-strict", "unofficial"]);
                if track.codec == "aac" {
                    // Transport streams keep the decoder's settings in every
                    // block. The rate FFmpeg measures differs between runs.
                    let rate = track.bit_rate.unwrap_or(256_000);
                    command.args(["-bsf:a", "aac_adtstoasc"]);
                    command.args(["-b:a", &rate.to_string()]);
                }
            }
            Work::EncodeSound { track, target } => {
                self.open(&mut command, &[], place);
                command.args(sound(track, target, edge, first == 0));
            }
        }
        if self.work.is_picture() {
            let scale = PICTURE_SCALE.to_string();
            command.args(["-video_track_timescale", &scale]);
        }
        // One fragment for each half second of film, written at once.
        let offset = HEAD_START_MS as f64 / 1000.0 - self.start;
        command
            .args(["-map_metadata", "-1", "-map_chapters", "-1"])
            .arg("-output_ts_offset")
            .arg(format!("{offset:.6}"))
            .args(["-f", "mp4", "-use_editlist", "0", "-write_btrt", "0"])
            // Otherwise a track without an edit list is moved to zero.
            .args(["-avoid_negative_ts", "disabled"])
            .args([
                "-movflags",
                "+empty_moov+delay_moov+default_base_moof+frag_discont",
            ])
            .args(["-frag_duration", "500000", "-flush_packets", "1"])
            .arg("pipe:1");
        command
    }

    /// Reads the film from `place` on.
    fn open(&self, command: &mut Command, options: &[String], place: f64) {
        if place > 0.0 {
            command.args(["-noaccurate_seek", "-ss", &format!("{place:.3}")]);
        }
        command.args(options);
        if self.inherited {
            let path = Path::new("/proc/self/fd/0");
            command.arg("-i").arg(local_file(path));
        } else {
            self.film.name_to(command);
        }
    }

    /// Times at which an encoder has to start afresh, if any are left.
    fn edges_after(&self, first: usize) -> Option<String> {
        let end = (self.end(first) + 1).min(self.grid.len());
        let edges = self.grid.edges().get(first + 1..end)?;
        let times = edges.iter().map(|edge| {
            format!("{:.4}", *edge as f64 / 1000.0 + self.start - EARLY)
        });
        let times = times.collect::<Vec<_>>().join(",");
        (!times.is_empty()).then_some(times)
    }
}

fn picture_tag(track: &VideoTrack, base_layer: bool) -> &'static str {
    match track.codec.as_str() {
        "h264" => "avc1",
        // Only a player for Dolby Vision may touch these colours.
        "hevc" if track.needs_dolby_vision() && !base_layer => "dvh1",
        "hevc" => "hvc1",
        "av1" => "av01",
        "vp9" => "vp09",
        _ => "mp4v",
    }
}

/// Encodes sound so that every run divides it into the same blocks.
fn sound(
    track: &AudioTrack,
    target: &AudioTarget,
    from: f64,
    at_start: bool,
) -> Vec<String> {
    let block = match target.codec {
        AudioCodec::Aac => 1024,
        AudioCodec::Ac3 | AudioCodec::Eac3 => 1536,
    };
    let first = (from * f64::from(SOUND_RATE)) as i64 / block;
    // A few blocks early, for the encoder to settle.
    let first = (first - if at_start { 0 } else { 4 }).max(0) * block;
    // Where the number of channels changes on the way, as it does between a
    // film and advertisements, FFmpeg sets up a graph afresh. The second one
    // never sees that, so it can keep count of the time and fill gaps. FFmpeg
    // crashes when the first one has nothing to hand on, as after the end of
    // a soundtrack, so it begins with a single silent sample.
    let (layout, mix) = mix(track, target);
    let even = format!(
        "anullsrc=r={SOUND_RATE}:cl={layout}:n=1,atrim=end_sample=1,\
         asettb=AVTB[silence];\
         [0:{}]aformat=sample_fmts=fltp,{mix},aresample={SOUND_RATE},\
         asettb=AVTB[heard];[silence][heard]ainterleave[even]",
        track.index,
    );
    let timed = format!(
        "[even]atrim=start_pts={},\
         aresample={SOUND_RATE}:async=1:first_pts={first}[sound]",
        // Without that sample.
        first.max(1)
    );
    let bit_rate = target.bit_rate.to_string();
    let codec = target.codec.name();
    ["-filter_complex", &even, "-filter_complex", &timed]
        .into_iter()
        .chain(["-map", "[sound]", "-c:a", codec, "-b:a", &bit_rate])
        .map(String::from)
        .collect()
}

/// The layout for `target`, and what goes into each of its channels. Those a
/// track does not have are passed over.
fn mix(track: &AudioTrack, target: &AudioTarget) -> (&'static str, String) {
    let sides = |mix: &dyn Fn(char) -> String| [mix('L'), mix('R')].join("|");
    match target.channels {
        1 => ("mono", "aformat=channel_layouts=mono".into()),
        // Speech sits in the centre: keep it as loud as the sides, and what
        // comes from behind a little quieter. `<` lowers it all until nothing
        // clips.
        2 => {
            let sides = sides(&|side| {
                format!(
                    "F{side}<F{side}+FC+0.7*F{side}C+0.6*S{side}+0.6*B{side}\
                     +0.42*BC"
                )
            });
            ("stereo", format!("pan=stereo|{sides}"))
        }
        // The one layout with more channels that every decoder knows.
        _ => {
            let (layout, back) = match target.codec {
                AudioCodec::Aac => ("5.1", 'B'),
                AudioCodec::Ac3 | AudioCodec::Eac3 => ("5.1(side)", 'S'),
            };
            // As loud together as they were apart.
            let share = if track.channels > 6 { 0.707 } else { 1.0 };
            let front = |side| format!("F{side}=F{side}+0.707*F{side}C");
            let behind = |side| {
                format!("{back}{side}={share}*S{side}+{share}*B{side}+0.707*BC")
            };
            let mix = format!(
                "pan={layout}|{}|FC=FC|LFE=LFE|{}",
                sides(&front),
                sides(&behind)
            );
            (layout, mix)
        }
    }
}
