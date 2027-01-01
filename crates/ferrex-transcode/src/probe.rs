//! Asking FFprobe what is in a file, and reading its answer.

use crate::{
    codec_string,
    input::Input,
    inspect::{Chapter, ChapterTicks, chapters_from_ticks},
    tools::{ToolError, Tools},
};
use ferrex_model::playback::facts::{
    AudioTrack, Chroma, Color, DolbyVision, Label, LightLevel, Mastering,
    MediaFacts, Ratio, SubtitleForm, SubtitleTrack, Transfer, VideoTrack,
};
use ferrex_presentation::track_selection::{
    AudioTrackRole, resolve_audio_track_role,
};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use std::{collections::HashMap, time::Duration};
use tokio::process::Command;

const OUTPUT_LIMIT: usize = 8 << 20;
pub(crate) const MAX_TRACKS: usize = 512;
const CHAPTERS: &str = "chapter=time_base,start,end:chapter_tags=title";

/// Asks FFprobe about one file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Probe<'a> {
    pub tools: &'a Tools,
    pub film: &'a Input,
    pub timeout: Duration,
    /// Give way to everything else the machine does.
    pub background: bool,
}

impl Probe<'_> {
    pub(crate) fn command(&self) -> Command {
        let mut command = self.film.ffprobe(self.tools);
        if self.background {
            Tools::in_background(&mut command);
        }
        command.args(["-v", "error", "-protocol_whitelist", "file"]);
        if self.film.is_remote() {
            // A few bytes of a file that nobody here has made can ask for a
            // lot of memory and time.
            command
                .args(["-probesize", "8388608"])
                .args(["-analyzeduration", "5000000"])
                .args(["-max_alloc", "268435456"])
                .args(["-max_streams", &MAX_TRACKS.to_string()]);
        }
        command
    }

    async fn json<T: DeserializeOwned>(
        &self,
        arguments: &[&str],
    ) -> Result<T, ToolError> {
        let mut command = self.command();
        command.args(arguments).args(["-of", "json"]);
        self.film.name_to(&mut command);
        let output = Tools::output(command, OUTPUT_LIMIT, self.timeout).await?;
        serde_json::from_slice(&output)
            .map_err(|error| ToolError::Failed(error.to_string()))
    }

    /// Streams and container, from the headers and first few megabytes.
    pub(crate) async fn streams(&self) -> Result<Report, ToolError> {
        self.json(&["-show_streams", "-show_format"]).await
    }

    pub(crate) async fn streams_with_chapters(
        &self,
    ) -> Result<Report, ToolError> {
        let result = self
            .json(&["-show_streams", "-show_format", "-show_entries", CHAPTERS])
            .await;
        match result {
            // A huge or malformed table cannot cost us the inspection.
            // Discard diagnostics from the request that included titles.
            Err(ToolError::TooMuchOutput | ToolError::Failed(_)) => {
                self.streams().await
            }
            other => other,
        }
    }

    /// Side data of the first picture. HDR10+ exists only inside the video,
    /// and some files describe their grading display only there.
    pub(crate) async fn first_picture(
        &self,
        stream: u32,
    ) -> Result<Option<Vec<SideData>>, ToolError> {
        #[derive(Deserialize)]
        struct Frames {
            #[serde(default)]
            frames: Vec<Frame>,
        }
        #[derive(Deserialize)]
        struct Frame {
            #[serde(default)]
            side_data_list: Vec<SideData>,
        }
        let frames: Frames = self
            .json(&[
                "-select_streams",
                &stream.to_string(),
                "-read_intervals",
                "%+#1",
                "-show_frames",
                "-show_entries",
                "frame=side_data_list",
            ])
            .await?;
        Ok(frames
            .frames
            .into_iter()
            .next()
            .map(|frame| frame.side_data_list))
    }
}

#[derive(Deserialize)]
pub(crate) struct Report {
    chapters: Option<Vec<ChapterEntry>>,
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    format: Format,
}

#[derive(Deserialize)]
struct ChapterEntry {
    time_base: String,
    start: i64,
    end: i64,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Format {
    format_name: String,
    #[serde(deserialize_with = "lenient")]
    duration: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    start_time: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    bit_rate: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Stream {
    index: u32,
    codec_type: String,
    codec_name: String,
    codec_tag_string: Option<String>,
    profile: Option<String>,
    #[serde(deserialize_with = "lenient")]
    level: Option<i64>,
    #[serde(deserialize_with = "lenient")]
    width: Option<u32>,
    #[serde(deserialize_with = "lenient")]
    height: Option<u32>,
    pix_fmt: Option<String>,
    sample_aspect_ratio: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    field_order: Option<String>,
    color_range: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    chroma_location: Option<String>,
    #[serde(deserialize_with = "lenient")]
    bits_per_raw_sample: Option<u8>,
    #[serde(deserialize_with = "lenient")]
    bit_rate: Option<u64>,
    #[serde(deserialize_with = "lenient")]
    duration: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    channels: Option<u16>,
    channel_layout: Option<String>,
    #[serde(deserialize_with = "lenient")]
    sample_rate: Option<u32>,
    disposition: HashMap<String, u8>,
    tags: HashMap<String, String>,
    side_data_list: Vec<SideData>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct SideData {
    side_data_type: String,
    #[serde(deserialize_with = "lenient")]
    rotation: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    dv_profile: Option<u8>,
    #[serde(deserialize_with = "lenient")]
    dv_level: Option<u8>,
    #[serde(deserialize_with = "lenient")]
    dv_bl_signal_compatibility_id: Option<u8>,
    #[serde(deserialize_with = "lenient")]
    el_present_flag: Option<u8>,
    red_x: Option<String>,
    red_y: Option<String>,
    green_x: Option<String>,
    green_y: Option<String>,
    blue_x: Option<String>,
    blue_y: Option<String>,
    white_point_x: Option<String>,
    white_point_y: Option<String>,
    min_luminance: Option<String>,
    max_luminance: Option<String>,
    #[serde(deserialize_with = "lenient")]
    max_content: Option<u32>,
    #[serde(deserialize_with = "lenient")]
    max_average: Option<u32>,
}

/// FFprobe writes some numbers as text and prints `N/A` for a missing one.
/// Neither, nor a number out of range, should lose the rest of the report.
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: std::str::FromStr,
{
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Number(number) => number.to_string().parse().ok(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    })
}

#[cfg(target_os = "linux")]
fn inherited_probe(tools: &Tools, input: std::fs::File) -> Command {
    let mut command = tools.ffprobe();
    command.stdin(std::process::Stdio::from(input)).args([
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        crate::tools::VIDEO_CONTAINERS,
        "-probesize",
        "8388608",
        "-analyzeduration",
        "5000000",
        "-max_alloc",
        "67108864",
    ]);
    command
}

#[cfg(target_os = "linux")]
fn marker_probe(tools: &Tools, input: std::fs::File) -> Command {
    let mut command = inherited_probe(tools, input);
    Tools::in_background(&mut command);
    // The job already carries the duration. Avoid a second seek to
    // estimate it on MPEG transport and program streams.
    command.args([
        "-threads",
        "1",
        "-max_streams",
        &MAX_TRACKS.to_string(),
        "-skip_estimate_duration_from_pts",
        "1",
    ]);
    command
}

#[cfg(target_os = "linux")]
pub(crate) async fn inherited_chapters(
    tools: &Tools,
    input: std::fs::File,
    timeout: Duration,
) -> Result<Vec<Chapter>, ToolError> {
    let mut command = marker_probe(tools, input);
    command.args([
        "-show_entries",
        &format!("format=start_time:{CHAPTERS}"),
        "-of",
        "json",
        "file:/proc/self/fd/0",
    ]);
    let invalid = || ToolError::Failed("invalid chapter table".into());
    let data = Tools::output(command, 512 << 10, timeout).await.map_err(
        |e| match e {
            ToolError::Failed(_) => invalid(),
            _ => e,
        },
    )?;
    serde_json::from_slice::<Report>(&data)
        .ok()
        .and_then(|mut report| report.take_chapters())
        .ok_or_else(invalid)
}

#[cfg(target_os = "linux")]
pub(crate) async fn analysis_facts(
    tools: &Tools,
    input: std::fs::File,
) -> Result<MediaFacts, ToolError> {
    let mut command = marker_probe(tools, input);
    command.args([
        "-max_pixels",
        &crate::editing::MAX_PIXELS.to_string(),
        "-show_entries",
        "format=format_name,start_time:stream=index,codec_name,codec_type,\
        width,height,pix_fmt,color_transfer,channels,sample_rate:\
        stream_disposition:stream_tags=language,title:\
        stream_side_data=side_data_type,dv_version_major,dv_profile,dv_level,\
        dv_bl_signal_compatibility_id,el_present_flag",
        "-of",
        "json",
        "file:/proc/self/fd/0",
    ]);
    let data =
        Tools::output(command, 512 << 10, Duration::from_secs(15)).await?;
    let invalid =
        || ToolError::Failed("unsupported media clock or streams".into());
    let report: Report =
        serde_json::from_slice(&data).map_err(|_| invalid())?;
    if report.streams.len() > MAX_TRACKS
        || !report.format.start_time.is_some_and(f64::is_finite)
    {
        return Err(invalid());
    }
    // A file with an unreadable soundtrack isn't a silent film.
    let tracks = report
        .streams
        .iter()
        .filter(|s| s.codec_type == "audio")
        .count();
    report
        .facts()
        .filter(|facts| facts.audio.len() == tracks)
        .ok_or_else(invalid)
}

#[cfg(target_os = "linux")]
pub(crate) async fn inherited_video(
    tools: &Tools,
    input: std::fs::File,
    timeout: Duration,
) -> Result<Option<MediaFacts>, ToolError> {
    let mut command = inherited_probe(tools, input);
    command.args([
        "-show_streams",
        "-show_format",
        "-of",
        "json",
        "file:/proc/self/fd/0",
    ]);
    let data = Tools::output(command, OUTPUT_LIMIT, timeout).await?;
    let report: Report = serde_json::from_slice(&data)
        .map_err(|error| ToolError::Failed(error.to_string()))?;
    // Do not renumber another subtitle when a track has no known decoder.
    let subtitles = report
        .streams
        .iter()
        .filter(|s| s.codec_type == "subtitle")
        .count();
    Ok(report.facts().filter(|f| f.subtitles.len() == subtitles))
}

impl Report {
    /// Reject the entire list on bad timing or overflow. Dropping a single
    /// row could turn a scene between two credit blocks into an apparent end.
    pub(crate) fn take_chapters(&mut self) -> Option<Vec<Chapter>> {
        let entries = self.chapters.take()?;
        let origin_us = self
            .format
            .start_time
            .filter(|t| t.is_finite())
            .map(|t| (t * 1_000_000.0).round() as i64);
        chapters_from_ticks(
            origin_us,
            entries.iter().map(|entry| {
                let (num, den) = entry.time_base.split_once('/')?;
                Some(ChapterTicks {
                    start: entry.start,
                    end: entry.end,
                    numerator: num.parse().ok()?,
                    denominator: den.parse().ok()?,
                    title: entry
                        .tags
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("title"))
                        .map(|(_, text)| text.as_str())
                        .unwrap_or_default(),
                })
            }),
        )
    }

    /// `None` when the file has no moving picture.
    pub(crate) fn facts(self) -> Option<MediaFacts> {
        let mut facts = MediaFacts {
            container: container(&self.format.format_name),
            duration: self
                .format
                .duration
                .filter(|length| length.is_finite() && *length > 0.0),
            start: self
                .format
                .start_time
                .filter(|start| start.is_finite())
                .unwrap_or(0.0),
            bit_rate: self.format.bit_rate.filter(|rate| *rate > 0),
            video: Vec::new(),
            audio: Vec::new(),
            subtitles: Vec::new(),
            fonts: 0,
        };
        let longest = self
            .streams
            .iter()
            .filter_map(|stream| stream.duration)
            .filter(|length| length.is_finite())
            .fold(0.0, f64::max);
        if facts.duration.is_none() && longest > 0.0 {
            facts.duration = Some(longest);
        }
        for stream in self.streams.into_iter().take(MAX_TRACKS) {
            match stream.codec_type.as_str() {
                "video" => {
                    facts.video.extend(stream.video(&facts.container));
                }
                "audio" => facts.audio.extend(stream.audio()),
                "subtitle" => facts.subtitles.extend(stream.subtitle()),
                "attachment" if stream.is_font() => facts.fonts += 1,
                _ => {}
            }
        }
        // Some files carry a poster as an ordinary stream.
        if facts.video.iter().any(|track| !is_still(&track.codec)) {
            facts.video.retain(|track| !is_still(&track.codec));
        }
        (!facts.video.is_empty()).then_some(facts)
    }
}

impl Stream {
    fn flag(&self, name: &str) -> bool {
        self.disposition.get(name).is_some_and(|set| *set != 0)
    }

    fn tag(&self, name: &str) -> Option<String> {
        self.tags
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    fn label(&self) -> Label {
        Label {
            language: self
                .tag("language")
                .filter(|language| !language.eq_ignore_ascii_case("und")),
            title: self.tag("title"),
            default: self.flag("default"),
            forced: self.flag("forced"),
            commentary: self.flag("comment"),
            hearing_impaired: self.flag("hearing_impaired"),
            visual_impaired: self.flag("visual_impaired"),
        }
    }

    /// Matroska writers note the rate of each track, FFprobe measures others.
    fn rate(&self) -> Option<u64> {
        self.bit_rate
            .or_else(|| self.tag("BPS")?.parse().ok())
            .or_else(|| self.tag("BPS-eng")?.parse().ok())
            .filter(|rate| *rate > 0)
    }

    fn is_font(&self) -> bool {
        matches!(self.codec_name.as_str(), "ttf" | "otf")
            || self.tag("mimetype").is_some_and(|kind| {
                let kind = kind.to_ascii_lowercase();
                kind.contains("font") || kind.contains("opentype")
            })
    }

    fn video(self, container: &str) -> Option<VideoTrack> {
        if self.flag("attached_pic")
            || self.flag("still_image")
            || self.flag("timed_thumbnails")
        {
            return None;
        }
        let (width, height) = (self.width?, self.height?);
        if width == 0 || height == 0 || self.codec_name.is_empty() {
            return None;
        }
        let pixel_format = self.pix_fmt.clone().unwrap_or_default();
        let (chroma, bit_depth) =
            pixel_layout(&pixel_format, self.bits_per_raw_sample);
        let level = self.level.and_then(|level| u32::try_from(level).ok());
        let known = |value: &Option<String>| {
            value.clone().filter(|value| {
                !matches!(
                    value.as_str(),
                    "" | "unknown" | "unspecified" | "reserved"
                )
            })
        };
        let color = Color {
            primaries: known(&self.color_primaries),
            transfer: known(&self.color_transfer),
            matrix: known(&self.color_space),
            range: known(&self.color_range),
            chroma_location: known(&self.chroma_location),
        };
        let dolby_vision = self.side_data_list.iter().find_map(|data| {
            Some(DolbyVision {
                profile: data.dv_profile?,
                level: data.dv_level.unwrap_or(0),
                compatibility: data.dv_bl_signal_compatibility_id.unwrap_or(0),
                enhancement_layer: data
                    .el_present_flag
                    .is_some_and(|set| set != 0),
            })
        });
        let beneath = dolby_vision.as_ref().map(|dolby| dolby.compatibility);
        let transfer = match (color.transfer.as_deref(), beneath) {
            (Some("smpte2084"), _) => Transfer::Pq,
            (Some("arib-std-b67"), _) => Transfer::Hlg,
            // Not every file repeats what its Dolby Vision is laid over.
            (None, Some(1 | 6)) => Transfer::Pq,
            (None, Some(4)) => Transfer::Hlg,
            _ => Transfer::Sdr,
        };
        let mut track = VideoTrack {
            index: self.index,
            codec_string: None,
            level,
            width,
            height,
            bit_depth,
            chroma,
            pixel_format,
            frame_rate: frame_rate(&self.avg_frame_rate, &self.r_frame_rate),
            bit_rate: self.rate(),
            interlaced: matches!(
                self.field_order.as_deref(),
                Some("tt" | "bb" | "tb" | "bt")
            ),
            pixel_aspect: self
                .sample_aspect_ratio
                .as_deref()
                .and_then(|aspect| ratio(aspect, ':'))
                .filter(|aspect| aspect.0 != aspect.1),
            rotation: rotation(&self.side_data_list),
            transfer,
            color,
            mastering: None,
            light_level: None,
            hdr10_plus: false,
            dolby_vision,
            default: self.flag("default"),
            codec: self.codec_name,
            profile: self.profile,
            tag: self.codec_tag_string.filter(|_| container == "mp4"),
        };
        track.codec_string = codec_string::usual(&track);
        add_hdr_metadata(&mut track, &self.side_data_list);
        Some(track)
    }

    fn audio(self) -> Option<AudioTrack> {
        let channels = self.channels.filter(|channels| *channels > 0)?;
        let sample_rate = self.sample_rate.filter(|rate| *rate > 0)?;
        if self.codec_name.is_empty() || self.codec_name == "unknown" {
            return None;
        }
        let mut label = self.label();
        // Some MP4 writers put the track's only useful label here. Never
        // present a generic "SoundHandler" as the viewer's track title.
        let handler = self.tag("handler_name");
        match resolve_audio_track_role(
            AudioTrackRole::Unknown,
            handler.as_deref(),
        ) {
            AudioTrackRole::Commentary => label.commentary = true,
            AudioTrackRole::Description => label.visual_impaired = true,
            _ => {}
        }
        Some(AudioTrack {
            index: self.index,
            channels,
            matches_default: false,
            layout: self
                .channel_layout
                .clone()
                .filter(|layout| !layout.is_empty() && layout != "unknown"),
            sample_rate,
            bit_rate: self.rate(),
            atmos: self
                .profile
                .as_deref()
                .is_some_and(|profile| profile.contains("Atmos")),
            label,
            codec: self.codec_name,
            profile: self.profile,
        })
    }

    fn subtitle(self) -> Option<SubtitleTrack> {
        let form = match self.codec_name.as_str() {
            "" | "unknown" | "none" => return None,
            "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub" => {
                SubtitleForm::Image
            }
            _ => SubtitleForm::Text,
        };
        Some(SubtitleTrack {
            index: self.index,
            form,
            indexed: false,
            label: self.label(),
            codec: self.codec_name,
        })
    }
}

/// Forgets Dolby Vision that the file only claims to have. Some programs drop it
/// from every picture and leave the label, and a player that believes the label
/// shows nothing at all. `data` is what came with the first picture.
pub(crate) fn check_dolby_vision(track: &mut VideoTrack, data: &[SideData]) {
    let present = data
        .iter()
        .any(|data| data.side_data_type.starts_with("Dolby Vision"));
    // FFmpeg says nothing reliable about other codecs.
    if track.codec == "hevc" && !track.needs_dolby_vision() && !present {
        track.dolby_vision = None;
    }
}

/// Completes a track from side data found in the headers or the first picture.
pub(crate) fn add_hdr_metadata(track: &mut VideoTrack, data: &[SideData]) {
    for data in data {
        if data.side_data_type.contains("2094-40")
            || data.side_data_type.contains("HDR10+")
        {
            track.hdr10_plus = true;
        }
        track.mastering = track.mastering.or_else(|| data.mastering());
        track.light_level = track.light_level.or_else(|| {
            Some(LightLevel {
                max_content: data.max_content.filter(|level| *level > 0)?,
                max_frame_average: data.max_average.unwrap_or(0),
            })
        });
    }
}

impl SideData {
    fn mastering(&self) -> Option<Mastering> {
        let value = |text: &Option<String>| fraction(text.as_deref()?);
        let point =
            |x: &Option<String>, y: &Option<String>| -> Option<[f64; 2]> {
                Some([value(x)?, value(y)?])
            };
        Some(Mastering {
            red: point(&self.red_x, &self.red_y)?,
            green: point(&self.green_x, &self.green_y)?,
            blue: point(&self.blue_x, &self.blue_y)?,
            white: point(&self.white_point_x, &self.white_point_y)?,
            min_luminance: value(&self.min_luminance)?,
            max_luminance: value(&self.max_luminance)
                .filter(|peak| *peak > 0.0)?,
        })
    }
}

fn is_still(codec: &str) -> bool {
    matches!(
        codec,
        "mjpeg" | "png" | "bmp" | "gif" | "webp" | "tiff" | "jpegxl"
    )
}

fn container(name: &str) -> String {
    let has = |wanted: &str| name.split(',').any(|part| part == wanted);
    let name = if has("matroska") {
        "matroska"
    } else if has("mp4") {
        "mp4"
    } else {
        name.split(',').next().unwrap_or(name)
    };
    name.to_owned()
}

fn pixel_layout(format: &str, raw_depth: Option<u8>) -> (Chroma, u8) {
    let chroma = if format.contains("420")
        || matches!(format, "nv12" | "nv21" | "p010le" | "p012le" | "p016le")
    {
        Chroma::C420
    } else if format.contains("422") {
        Chroma::C422
    } else if format.contains("444") {
        Chroma::C444
    } else {
        Chroma::Other
    };
    // `yuv420p10le`, `gbrp12le`, `p010le`: the depth follows the last `p`.
    let written = format
        .trim_end_matches("le")
        .trim_end_matches("be")
        .rsplit_once('p')
        .and_then(|(_, depth)| depth.parse::<u8>().ok())
        .filter(|depth| (9..=16).contains(depth));
    let depth = written
        .or_else(|| raw_depth.filter(|depth| (8..=16).contains(depth)))
        .unwrap_or(8);
    (chroma, depth)
}

/// The average rate, unless it is missing or no real video could have it.
fn frame_rate(
    average: &Option<String>,
    nominal: &Option<String>,
) -> Option<Ratio> {
    [average, nominal]
        .into_iter()
        .filter_map(|rate| ratio(rate.as_deref()?, '/'))
        .find(|rate| (1.0..=480.0).contains(&rate.value()))
}

fn ratio(text: &str, separator: char) -> Option<Ratio> {
    let (numerator, denominator) = text.split_once(separator)?;
    Ratio::new(numerator.parse().ok()?, denominator.parse().ok()?)
}

fn fraction(text: &str) -> Option<f64> {
    let value = match text.split_once('/') {
        Some((numerator, denominator)) => {
            let denominator: f64 = denominator.trim().parse().ok()?;
            numerator.trim().parse::<f64>().ok()? / denominator
        }
        None => text.trim().parse().ok()?,
    };
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// FFmpeg reports how far the stored picture was turned anticlockwise.
fn rotation(data: &[SideData]) -> u16 {
    let turned = data.iter().find_map(|data| data.rotation).unwrap_or(0.0);
    if !turned.is_finite() {
        return 0;
    }
    ((-turned / 90.0).round() as i64).rem_euclid(4) as u16 * 90
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(json: &str) -> Option<MediaFacts> {
        serde_json::from_str::<Report>(json).unwrap().facts()
    }

    #[test]
    fn mp4_handlers_can_identify_special_audio_when_the_title_does_not() {
        let facts = facts(r#"{"streams":[
            {"index":0,"codec_name":"h264","codec_type":"video","width":640,"height":360},
            {"index":1,"codec_name":"aac","codec_type":"audio","channels":6,"sample_rate":"48000",
             "tags":{"handler_name":"SoundHandler"}},
            {"index":2,"codec_name":"aac","codec_type":"audio","channels":2,"sample_rate":"48000",
             "tags":{"handler_name":"English Audio Description","title":"English Stereo"}},
            {"index":3,"codec_name":"aac","codec_type":"audio","channels":2,"sample_rate":"48000",
             "tags":{"HANDLER_NAME":"Director Commentary"}}],
            "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2"}}"#).unwrap();
        assert_eq!(facts.audio[0].label, Label::default());
        assert!(facts.audio[1].label.visual_impaired);
        assert_eq!(
            facts.audio[1].label.title.as_deref(),
            Some("English Stereo")
        );
        assert!(facts.audio[2].label.commentary);
    }

    #[test]
    fn chapter_table_is_complete_private_and_on_the_playback_clock() {
        let read = |rows: serde_json::Value| {
            let value = serde_json::json!({
                "format": { "start_time": "1.250000" },
                "chapters": rows,
            });
            serde_json::from_value::<Report>(value)
                .unwrap()
                .take_chapters()
        };
        let row = serde_json::json!({
            "time_base": "1/90000", "start": 112500, "end": 292500,
            "tags": {"TITLE": "Private name"}
        });
        let rows = read(serde_json::json!([row])).unwrap();
        assert_eq!(rows[0].start_ms, 0);
        assert_eq!(rows[0].end_ms, 2000);
        assert_eq!(rows[0].title, "Private name");
        assert!(!format!("{rows:?}").contains("Private name"));
        assert_eq!(read(serde_json::json!([])), Some(vec![]));
        assert_eq!(read(serde_json::Value::Null), None);
        assert_eq!(read(serde_json::json!([row, row])), None);
        let mut invalid = row.clone();
        invalid["tags"]["TITLE"] =
            "a".repeat(crate::inspect::MAX_TITLE + 1).into();
        assert_eq!(read(serde_json::json!([invalid])), None);
        let mut bad_clock = row.clone();
        bad_clock["time_base"] = "1/0".into();
        assert_eq!(read(serde_json::json!([bad_clock])), None);
        let mut negative = row;
        negative["start"] = 112499.into();
        assert_eq!(read(serde_json::json!([negative])), None);
    }

    #[test]
    fn an_ultra_hd_film_is_described_in_full() {
        let facts = facts(
            r#"{"streams":[
            {"index":0,"codec_name":"hevc","profile":"Main 10","codec_type":"video","width":3840,"height":2160,
             "sample_aspect_ratio":"1:1","pix_fmt":"yuv420p10le","level":153,"color_range":"tv",
             "color_space":"bt2020nc","color_transfer":"smpte2084","color_primaries":"bt2020",
             "chroma_location":"topleft","field_order":"progressive","r_frame_rate":"24000/1001",
             "avg_frame_rate":"24000/1001","disposition":{"default":1,"attached_pic":0},
             "tags":{"BPS-eng":"61000000"},
             "side_data_list":[
               {"side_data_type":"DOVI configuration record","dv_version_major":1,"dv_profile":7,"dv_level":6,
                "rpu_present_flag":1,"el_present_flag":1,"bl_present_flag":1,"dv_bl_signal_compatibility_id":6},
               {"side_data_type":"Content light level metadata","max_content":1000,"max_average":400},
               {"side_data_type":"Mastering display metadata","red_x":"34000/50000","red_y":"16000/50000",
                "green_x":"13250/50000","green_y":"34500/50000","blue_x":"7500/50000","blue_y":"3000/50000",
                "white_point_x":"15635/50000","white_point_y":"16450/50000",
                "min_luminance":"1/10000","max_luminance":"40000000/10000"}]},
            {"index":1,"codec_name":"truehd","profile":"Dolby TrueHD + Dolby Atmos","codec_type":"audio",
             "sample_rate":"48000","channels":8,"channel_layout":"7.1","bit_rate":"N/A",
             "disposition":{"default":1},"tags":{"language":"eng","title":"TrueHD 7.1 Atmos"}},
            {"index":2,"codec_name":"hdmv_pgs_subtitle","codec_type":"subtitle",
             "disposition":{"default":0,"forced":1},"tags":{"LANGUAGE":"und"}},
            {"index":3,"codec_name":"mjpeg","codec_type":"video","width":600,"height":900,
             "disposition":{"attached_pic":1}},
            {"index":4,"codec_type":"attachment","codec_name":"ttf","tags":{"mimetype":"application/x-truetype-font"}}],
            "format":{"format_name":"matroska,webm","start_time":"0.000000","duration":"7200.5","bit_rate":"70000000"}}"#,
        )
        .unwrap();
        assert_eq!(facts.container, "matroska");
        assert_eq!(facts.video.len(), 1);
        let video = &facts.video[0];
        assert_eq!((video.bit_depth, video.chroma), (10, Chroma::C420));
        assert_eq!(video.transfer, Transfer::Pq);
        assert_eq!(video.bit_rate, Some(61_000_000));
        assert_eq!(video.frame_rate, Some(Ratio(24000, 1001)));
        assert_eq!(video.pixel_aspect, None);
        assert_eq!(video.light_level.unwrap().max_content, 1000);
        assert_eq!(video.mastering.unwrap().max_luminance, 4000.0);
        let dolby = video.dolby_vision.unwrap();
        assert!(dolby.enhancement_layer && dolby.profile == 7);
        assert!(!video.needs_dolby_vision());
        assert!(facts.audio[0].atmos);
        assert_eq!(facts.audio[0].bit_rate, None);
        assert_eq!(facts.audio[0].label.language.as_deref(), Some("eng"));
        assert_eq!(facts.subtitles[0].form, SubtitleForm::Image);
        assert!(facts.subtitles[0].label.forced);
        assert_eq!(facts.subtitles[0].label.language, None);
        assert_eq!(facts.fonts, 1);
        // What is stored reads back unchanged.
        let stored = serde_json::to_string(&facts).unwrap();
        assert_eq!(serde_json::from_str::<MediaFacts>(&stored).unwrap(), facts);
    }

    #[test]
    fn old_and_odd_video_is_described_not_refused() {
        let facts = facts(
            r#"{"streams":[
            {"index":0,"codec_name":"mpeg2video","profile":"Main","codec_type":"video","width":720,"height":576,
             "sample_aspect_ratio":"64:45","pix_fmt":"yuv422p","level":8,"field_order":"tt",
             "avg_frame_rate":"0/0","r_frame_rate":"25/1","color_transfer":"unknown",
             "side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]},
            {"index":1,"codec_name":"aac","codec_type":"audio","sample_rate":"0","channels":0},
            {"index":2,"codec_name":"dts","profile":"DTS-HD MA","codec_type":"audio","sample_rate":"48000",
             "channels":6,"channel_layout":"5.1(side)"}],
            "format":{"format_name":"mpegts","start_time":"1.4","duration":"N/A"}}"#,
        )
        .unwrap();
        let video = &facts.video[0];
        assert!(video.interlaced);
        assert_eq!(video.pixel_aspect, Some(Ratio(64, 45)));
        assert_eq!((video.chroma, video.bit_depth), (Chroma::C422, 8));
        assert_eq!(video.frame_rate, Some(Ratio(25, 1)));
        assert_eq!(video.rotation, 90);
        assert_eq!(video.color.transfer, None);
        assert_eq!((facts.duration, facts.start), (None, 1.4));
        assert_eq!(facts.audio.len(), 1);
        assert_eq!(facts.audio[0].layout.as_deref(), Some("5.1(side)"));
    }

    #[test]
    fn only_an_mp4_file_has_its_own_name_for_a_codec() {
        let tag = |format: &str, tag: &str| {
            let film = facts(&format!(
                r#"{{"streams":[{{"index":0,"codec_name":"hevc","codec_tag_string":"{tag}","codec_type":"video",
                "width":1920,"height":1080}}],"format":{{"format_name":"{format}"}}}}"#
            ));
            film.unwrap().video.remove(0).tag
        };
        let mp4 = tag("mov,mp4,m4a,3gp,3g2,mj2", "hev1");
        assert_eq!(mp4.as_deref(), Some("hev1"));
        assert_eq!(tag("matroska,webm", "[0][0][0][0]"), None);
    }

    #[test]
    fn a_poster_is_not_a_film_but_motion_jpeg_can_be() {
        let picture = r#"{"index":0,"codec_name":"mjpeg","codec_type":"video","width":640,"height":480,"pix_fmt":"yuvj420p"}"#;
        let film = r#"{"index":1,"codec_name":"h264","codec_type":"video","width":320,"height":240,"pix_fmt":"yuv420p"}"#;
        let format = r#""format":{"format_name":"avi","duration":"5"}"#;
        let both =
            facts(&format!(r#"{{"streams":[{picture},{film}],{format}}}"#))
                .unwrap();
        assert_eq!(both.video.len(), 1);
        assert_eq!(both.video[0].codec, "h264");
        let alone =
            facts(&format!(r#"{{"streams":[{picture}],{format}}}"#)).unwrap();
        assert_eq!(alone.video[0].codec, "mjpeg");
        assert!(
            facts(r#"{"streams":[],"format":{"format_name":"mp3"}}"#).is_none()
        );
    }

    #[test]
    fn pixel_formats_give_depth_and_chroma() {
        for (format, raw, expected) in [
            ("yuv420p", None, (Chroma::C420, 8)),
            ("yuvj420p", None, (Chroma::C420, 8)),
            ("yuv420p10le", Some(10), (Chroma::C420, 10)),
            ("p010le", None, (Chroma::C420, 10)),
            ("yuv444p12le", None, (Chroma::C444, 12)),
            ("yuv422p10be", None, (Chroma::C422, 10)),
            ("gbrp10le", None, (Chroma::Other, 10)),
            ("gray", Some(8), (Chroma::Other, 8)),
            ("", None, (Chroma::Other, 8)),
        ] {
            assert_eq!(pixel_layout(format, raw), expected, "{format}");
        }
    }

    #[test]
    fn rotation_is_what_the_player_must_apply() {
        for (reported, expected) in [
            (-90.0, 90),
            (90.0, 270),
            (180.0, 180),
            (-180.0, 180),
            (0.0, 0),
        ] {
            let data = [SideData {
                rotation: Some(reported),
                ..Default::default()
            }];
            assert_eq!(rotation(&data), expected, "{reported}");
        }
    }
}
