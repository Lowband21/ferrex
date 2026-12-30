//! Choosing the smallest change that plays a file well on a device.
//!
//! Every way in which one of the device's players could play the file is a
//! candidate, with what the viewer would lose by it. The least loss wins, then
//! the least work for the server, then the player the app prefers. A file the
//! device plays without loss is therefore always played as it is. So is any
//! other file that the viewer wants as it is, until that has failed.

mod candidate;
mod fit;
mod ladder;
mod tracks;

pub(crate) use fit::{codec_label, container_label, hdr_label, sound_label};
pub(crate) use ladder::inside;
pub(crate) use tracks::{audio_role, preferred_audio};
pub use tracks::{default_audio, program_audio_index};

use crate::{
    keyframes::KeyframeIndex,
    subtitles::{self, Beside},
};
use ferrex_model::playback::{
    defaults::PlaybackDefaults,
    device::{Device, Player, SubtitleFormat},
    facts::{
        AudioTrack, Label, MediaFacts, Ratio, SubtitleForm, Transfer,
        VideoTrack,
    },
    plan::{
        Method, PlaybackRequest, Quality, Reason, ReasonKind, SubtitleChoice,
    },
};
use serde::{Deserialize, Serialize};

/// Everything a decision depends on, apart from what the server can convert.
#[derive(Debug, Clone, Copy)]
pub struct Situation<'a> {
    pub facts: &'a MediaFacts,
    /// Where the main picture can be entered. Without it the picture cannot
    /// be copied into a stream.
    pub keyframes: Option<&'a KeyframeIndex>,
    /// Subtitle files beside the video.
    pub files: &'a [Beside],
    /// What this viewer usually hears and reads.
    pub defaults: &'a PlaybackDefaults,
    pub request: &'a PlaybackRequest,
}

impl<'a> Situation<'a> {
    /// Every subtitle track, those inside the video first.
    fn subtitles(&self) -> impl Iterator<Item = Subtitle<'a>> + use<'a> {
        let MediaFacts { container, .. } = self.facts;
        let inside = self.facts.subtitles.iter().map(|track| Subtitle {
            source: SubtitleSource::Track(track.index),
            codec: &track.codec,
            form: track.form,
            label: &track.label,
            readable: subtitles::readable(container, &track.codec),
        });
        inside.chain(self.files.iter().map(|file| Subtitle {
            source: SubtitleSource::File(&file.name),
            codec: &file.codec,
            form: file.form,
            label: &file.label,
            readable: file.form == SubtitleForm::Text,
        }))
    }
}

/// What this server's hardware can do.
pub trait Converter {
    /// Whether anything can be made of a file at all, even a copy.
    fn works(&self) -> bool {
        true
    }

    /// The width and height of the largest picture it may make.
    fn largest(&self) -> (u32, u32) {
        (u32::MAX, u32::MAX)
    }

    /// Whether it can draw subtitles into a picture.
    fn draws(&self) -> bool {
        false
    }

    /// What it can make of `wanted` in time: the same, or a smaller picture.
    /// `None` when it cannot produce that codec or range, or not in time.
    fn convert(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget>;

    /// The same if it had nothing else to do.
    fn convert_alone(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        self.convert(source, wanted)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub player: String,
    pub method: Method,
    pub reasons: Vec<Reason>,
    /// `None` for the original.
    pub stream: Option<Stream>,
    /// The soundtrack that plays, by its index in the file.
    #[serde(default)]
    pub audio: Option<u32>,
    pub subtitle: Option<Shown>,
}

/// What the server makes of the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    /// The same film in falling quality; more than one only while a
    /// connection is slow and the player changes between them itself.
    pub video: Vec<VideoForm>,
    /// Which of them the connection carries now.
    pub first: usize,
    /// The soundtrack that plays, then the others the player may change to.
    pub audio: Vec<AudioForm>,
    /// Subtitles that travel as text for the player to draw.
    #[serde(default)]
    pub subtitles: Vec<SubtitleChoice>,
    /// Which of them is on from the start.
    #[serde(default)]
    pub subtitle: Option<usize>,
    /// For mpv, which has FFmpeg read the stream: it takes the first variant
    /// and knows nothing of what only another one has.
    #[serde(default)]
    pub one_variant: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoForm {
    Copy,
    Encode(VideoTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    Hevc,
}

impl VideoCodec {
    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
        }
    }
}

/// A picture to encode. It is always progressive, upright and has square
/// pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoTarget {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    /// SDR also means tone-mapped when the source is HDR.
    pub transfer: Transfer,
    pub bit_depth: u8,
    pub frame_rate: Option<Ratio>,
    /// Average bits per second.
    pub bit_rate: u64,
    /// Whether a connection carries hardly more than that, so that no moment
    /// may take much more either.
    #[serde(default)]
    pub steady: bool,
    /// Subtitles to draw into the picture.
    pub burn: Option<SubtitleChoice>,
}

impl VideoTarget {
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The same at another size, with as many bits as that needs.
    pub(crate) fn shrunk(&self, (width, height): (u32, u32)) -> Self {
        let area = |(width, height)| f64::from(width) * f64::from(height);
        let share = area((width, height)) / area(self.size()).max(1.0);
        Self {
            width,
            height,
            bit_rate: (self.bit_rate as f64 * share.powf(0.75)) as u64,
            ..self.clone()
        }
    }

    /// The lowest level, as the codec counts, that allows this size, frame
    /// rate and bit rate. Playlists announce it before anything is encoded.
    pub fn level(&self) -> u32 {
        self.limits().number
    }

    /// The most bits a second an encoder may use for a moment.
    pub fn peak_rate(&self) -> u64 {
        let percent = if self.steady { 115 } else { 150 };
        (self.bit_rate * percent / 100).min(self.limits().bit_rate)
    }

    /// The most bits a decoder has to hold. An encoder may spend them all on
    /// the first pictures. No level promises less than one second at its
    /// highest rate, and NVIDIA's encoder refuses more than the level
    /// promises.
    pub fn buffer(&self) -> u64 {
        let seconds = if self.steady { 1 } else { 2 };
        (self.peak_rate() * seconds).min(self.limits().bit_rate)
    }

    fn limits(&self) -> &'static Level {
        let rate = self.frame_rate.map_or(30.0, |rate| rate.value().ceil());
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        let (levels, size) = match self.codec {
            VideoCodec::H264 => {
                let blocks = (width / 16.0).ceil() * (height / 16.0).ceil();
                (&H264_LEVELS[..], blocks)
            }
            VideoCodec::Hevc => (&HEVC_LEVELS[..], width * height),
        };
        let fitting = levels.iter().find(|level| {
            size <= level.size
                && size * rate <= level.speed
                // Leaves room above the average.
                && self.bit_rate <= level.bit_rate / 5 * 4
        });
        fitting.unwrap_or(&levels[levels.len() - 1])
    }
}

/// What a decoder for a level has to manage.
#[derive(Debug)]
struct Level {
    number: u32,
    /// Blocks of 16 × 16 pixels in a picture for H.264, pixels for HEVC.
    size: f64,
    /// The same in a second.
    speed: f64,
    bit_rate: u64,
}

const fn level(number: u32, size: f64, speed: f64, bit_rate: u64) -> Level {
    Level {
        number,
        size,
        speed,
        bit_rate,
    }
}

/// High profile.
const H264_LEVELS: [Level; 7] = [
    level(31, 3600.0, 108_000.0, 17_500_000),
    level(40, 8192.0, 245_760.0, 25_000_000),
    level(41, 8192.0, 245_760.0, 62_500_000),
    level(42, 8704.0, 522_240.0, 62_500_000),
    level(51, 36_864.0, 983_040.0, 300_000_000),
    level(52, 36_864.0, 2_073_600.0, 300_000_000),
    level(62, 139_264.0, 16_711_680.0, 800_000_000),
];
/// Main tier, the one that televisions and phones have.
const HEVC_LEVELS: [Level; 7] = [
    level(93, 983_040.0, 33_177_600.0, 10_000_000),
    level(120, 2_228_224.0, 66_846_720.0, 12_000_000),
    level(123, 2_228_224.0, 133_693_440.0, 20_000_000),
    level(150, 8_912_896.0, 267_386_880.0, 25_000_000),
    level(153, 8_912_896.0, 534_773_760.0, 40_000_000),
    level(156, 8_912_896.0, 1_069_547_520.0, 60_000_000),
    level(186, 35_651_584.0, 4_278_190_080.0, 240_000_000),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioForm {
    pub track: u32,
    /// `None` copies it.
    pub encode: Option<AudioTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTarget {
    pub codec: AudioCodec,
    pub channels: u16,
    pub bit_rate: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    Aac,
    Ac3,
    Eac3,
}

impl AudioCodec {
    pub fn name(self) -> &'static str {
        match self {
            Self::Aac => "aac",
            Self::Ac3 => "ac3",
            Self::Eac3 => "eac3",
        }
    }
}

/// The subtitles that are on, and how they get on the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub choice: SubtitleChoice,
    pub by: ShownBy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShownBy {
    Player,
    File,
    Picture,
    /// Nothing available can show them.
    Nobody,
}

/// Nothing on this device or server can play the file, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unplayable {
    pub reasons: Vec<Reason>,
}

/// The part of a file that is played: one picture, one soundtrack and at most
/// one subtitle track.
#[derive(Debug, Clone, Copy)]
struct Selection<'a> {
    video: &'a VideoTrack,
    audio: Option<&'a AudioTrack>,
    subtitle: Option<Subtitle<'a>>,
}

#[derive(Debug, Clone, Copy)]
struct Subtitle<'a> {
    source: SubtitleSource<'a>,
    codec: &'a str,
    form: SubtitleForm,
    label: &'a Label,
    /// Whether the server can get at its words.
    readable: bool,
}

#[derive(Debug, Clone, Copy)]
enum SubtitleSource<'a> {
    Track(u32),
    File(&'a str),
}

impl Subtitle<'_> {
    fn choice(&self) -> SubtitleChoice {
        match self.source {
            SubtitleSource::Track(index) => SubtitleChoice::Track(index),
            SubtitleSource::File(name) => SubtitleChoice::File(name.into()),
        }
    }

    fn styled(&self) -> bool {
        matches!(self.codec, "ass" | "ssa")
    }
}

/// Decides how `situation.request.device` plays the file.
pub fn plan(
    situation: &Situation<'_>,
    server: &dyn Converter,
) -> Result<Plan, Unplayable> {
    let Some(selection) = tracks::select(situation, server) else {
        return Err(Unplayable {
            reasons: vec![Reason {
                kind: ReasonKind::VideoCodec,
                detail: None,
            }],
        });
    };
    let limits = Limits::of(situation, selection.video);
    let device = &situation.request.device;
    let mut candidates = Vec::new();
    let mut refused: Vec<(usize, Vec<Reason>)> = Vec::new();
    let players = || {
        let players = device.players.iter().enumerate();
        players.map(|(order, player)| Context {
            situation,
            selection,
            limits,
            player,
            device,
            order,
        })
    };
    for context in players() {
        match context.original() {
            Ok(candidate) => {
                refused.push((context.order, candidate.doubts.clone()));
                candidates.push(candidate);
            }
            Err(reasons) => refused.push((context.order, reasons)),
        }
        candidates.extend(context.streams(server));
    }
    let fault = || {
        let kind = players().find_map(|one| one.waits_for(server));
        kind.map(|kind| Reason { kind, detail: None })
    };
    let Some(best) = candidates.iter().min_by_key(|one| one.loss) else {
        let mut reasons = refused
            .into_iter()
            .min_by_key(|(_, reasons)| reasons.len())
            .map(|(_, reasons)| reasons)
            .unwrap_or_default();
        reasons.extend(fault());
        return Err(Unplayable { reasons });
    };
    let mut plan = best.clone().into_plan(
        situation,
        selection,
        limits,
        &candidates,
        &refused,
    );
    if best.is_too_much() {
        plan.reasons.extend(fault());
    }
    Ok(plan)
}

/// The same for a film that someone wants to see now. A device may play more
/// than it says, so what only its own words rule out is worth one try.
pub fn plan_or_try(
    situation: &Situation<'_>,
    server: &dyn Converter,
) -> Result<Plan, Unplayable> {
    let refused = match plan(situation, server) {
        Err(refused) => refused,
        planned => return planned,
    };
    // One would cost the viewer money, and the other passes.
    let waits = [ReasonKind::DataLimit, ReasonKind::ServerBusy];
    if refused.reasons.iter().any(|one| waits.contains(&one.kind)) {
        return Err(refused);
    }
    let request = PlaybackRequest {
        quality: Quality::Original,
        ..situation.request.clone()
    };
    let insists = Situation {
        request: &request,
        ..*situation
    };
    let Ok(mut plan) = plan(&insists, server) else {
        return Err(refused);
    };
    // The viewer did not ask for it.
    plan.reasons.retain(|one| one.kind != ReasonKind::Quality);
    Ok(plan)
}

/// The same server with nothing else to do.
struct Alone<'a>(&'a dyn Converter);

impl Converter for Alone<'_> {
    fn works(&self) -> bool {
        self.0.works()
    }

    fn largest(&self) -> (u32, u32) {
        self.0.largest()
    }

    fn draws(&self) -> bool {
        self.0.draws()
    }

    fn convert(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        self.0.convert_alone(source, wanted)
    }
}

/// The qualities a viewer can choose instead of the original: those this
/// server can make for this device in time. What it is too busy for now it may
/// have room for when they choose.
pub fn qualities(
    situation: &Situation<'_>,
    server: &dyn Converter,
) -> Vec<Quality> {
    let server = &Alone(server);
    let facts = situation.facts;
    let Some(video) = facts.main_video() else {
        return Vec::new();
    };
    let possible = |quality: &Quality| {
        let request = PlaybackRequest {
            quality: *quality,
            failed: Vec::new(),
            ..situation.request.clone()
        };
        let situation = Situation {
            request: &request,
            ..*situation
        };
        plan(&situation, server).is_ok_and(|plan| {
            let less = |one: &Reason| {
                let kinds = [ReasonKind::ServerSpeed, ReasonKind::ServerBusy];
                kinds.contains(&one.kind)
            };
            plan.method == Method::VideoConverted
                && !plan.reasons.iter().any(less)
        })
    };
    let (_, most) = server.largest();
    let allowed = |quality: &Quality| {
        quality.limits().is_some_and(|limits| limits.height <= most)
    };
    let choices = ladder::choices(video.display_size(), facts.bit_rate);
    let choices = choices.into_iter().filter(allowed).filter(possible);
    choices.collect()
}

/// How an app gets subtitles on the screen while something else plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// They are in what plays, for the player to draw.
    Player,
    /// The app loads them beside it.
    File(SubtitleFormat),
    /// The server has to make something else of the film.
    Server,
}

/// Every subtitle track that can be shown while `plan` plays, and how.
pub(crate) fn subtitle_ways<'a>(
    situation: &Situation<'a>,
    plan: &Plan,
    server: &dyn Converter,
) -> Vec<(SubtitleChoice, &'a Label, Way)> {
    let device = &situation.request.device;
    let mut players = device.players.iter();
    let Some(player) = players.find(|one| one.name == plan.player) else {
        return Vec::new();
    };
    let stream = player.stream.as_ref().filter(|_| server.works());
    let ways = situation.subtitles().filter_map(|one| {
        let format = || candidate::file_format(player, &one);
        let made = stream
            .map(|support| candidate::shown_with_stream(player, support, &one));
        let made = made.filter(|by| match by {
            ShownBy::Picture => server.draws(),
            by => *by != ShownBy::Nobody,
        });
        let now = match plan.stream {
            Some(_) => made,
            None => Some(candidate::shown_with_original(player, &one)),
        };
        let way = match (now, made) {
            (Some(ShownBy::Player), _) => Way::Player,
            (Some(ShownBy::File), _) => Way::File(format()?),
            (_, Some(_)) => Way::Server,
            _ => return None,
        };
        Some((one.choice(), one.label, way))
    });
    ways.collect()
}

/// The largest picture and rate this request allows.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Anything above this rate would stop to load.
    sendable: Option<u64>,
    /// The viewer pays for anything above this rate.
    allowed: Option<u64>,
    /// The viewer asked for exactly this.
    quality: Option<Quality>,
}

impl Limits {
    fn of(situation: &Situation<'_>, video: &VideoTrack) -> Self {
        let Situation { facts, request, .. } = situation;
        // A quality kept from another film may be more than this one has.
        let less = ladder::choices(video.display_size(), facts.bit_rate);
        let quality = Some(request.quality).filter(|one| less.contains(one));
        // Whoever chooses a quality by hand knows what it takes.
        let automatic =
            quality.is_none() && request.quality != Quality::Original;
        Self {
            sendable: request
                .connection
                .filter(|_| automatic)
                .map(|carried| carried / 100 * 85),
            allowed: request.limit.filter(|_| automatic),
            quality,
        }
    }

    /// The most bits a second that can be used.
    fn bit_rate(self) -> Option<u64> {
        self.sendable.into_iter().chain(self.allowed).min()
    }

    fn exceeded_by(self, rate: Option<u64>) -> bool {
        self.bit_rate().is_some_and(|most| above(rate, most))
    }

    fn forbids(self, rate: Option<u64>) -> bool {
        self.allowed.is_some_and(|most| above(rate, most))
    }
}

fn above(rate: Option<u64>, most: u64) -> bool {
    rate.is_none_or(|rate| rate > most)
}

struct Context<'a> {
    situation: &'a Situation<'a>,
    selection: Selection<'a>,
    limits: Limits,
    device: &'a Device,
    player: &'a Player,
    order: usize,
}

#[cfg(test)]
mod tests;
