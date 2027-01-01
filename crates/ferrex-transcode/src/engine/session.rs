//! One converted stream: all of its tracks and the names they go by.

use super::{
    command::Work,
    fragments::Head,
    grid::Grid,
    playlist::{self, Rendition},
    text::Text,
    track::{Film, Piece, Setup, Track, TrackError},
};
use crate::{
    hardware::{Now, Route},
    input::Input,
    keyframes::KeyframeIndex,
    plan::{AudioForm, Stream, VideoCodec, VideoForm, VideoTarget},
    subtitles::Beside,
};
use bytes::Bytes;
use ferrex_model::playback::facts::{
    AudioTrack, MediaFacts, Transfer, VideoTrack,
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// A stream one viewer watches.
#[derive(Debug)]
pub struct Session {
    /// What its conversions are counted under.
    number: u64,
    stream: Stream,
    grid: Grid,
    pictures: Vec<Picture>,
    sounds: Vec<Sound>,
    texts: Vec<Text>,
    /// The piece asked for last, on any track.
    near: AtomicUsize,
    /// The picture asked for last.
    picture: AtomicUsize,
}

/// What it takes to go on with a stream after a restart, while a player still
/// has its playlists and some of its pieces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    stream: Stream,
    grid: Grid,
    /// How each picture that is not copied is converted.
    routes: Vec<Option<Route>>,
    /// Marks of the heads that players have, pictures before sounds.
    heads: Vec<Option<u64>>,
}

#[derive(Debug)]
struct Picture {
    track: Arc<Track>,
    rendition: Rendition,
}

#[derive(Debug)]
struct Sound {
    track: Arc<Track>,
    source: AudioTrack,
    codec: String,
    channels: u16,
    bit_rate: u64,
}

/// Something a player can fetch.
#[derive(Debug)]
pub enum Asset {
    Playlist(String),
    /// What precedes the first piece of a track.
    Head(Bytes),
    Piece(Arc<Piece>),
    /// A piece of subtitles, as WebVTT.
    Text(Bytes),
}

/// What a stream is made from.
#[derive(Debug)]
pub struct Source<'a> {
    pub film: Input,
    pub facts: &'a MediaFacts,
    pub keyframes: Option<&'a KeyframeIndex>,
    /// Subtitle files beside the film.
    pub files: Vec<Beside>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    #[error("the file no longer has the tracks this stream was made from")]
    SourceChanged,
    #[error("no working way to convert this picture is left")]
    NoRoute,
    #[error("FFmpeg does not run")]
    NoTools,
}

impl Session {
    pub fn new(
        source: Source<'_>,
        stream: Stream,
        now: &Now,
    ) -> Result<Self, SessionError> {
        Self::create(source, stream, now, None)
    }

    /// Convert an already verified, open file. The workers inherit a clone
    /// of this handle, including workers made after a seek. Neither playback
    /// nor subtitle extraction resolves a library filename again.
    #[cfg(target_os = "linux")]
    pub fn from_handle(
        file: std::fs::File,
        facts: &MediaFacts,
        stream: Stream,
        now: &Now,
    ) -> Result<Self, SessionError> {
        Self::with_text(file, facts, stream, now, None)
    }

    /// Render a checked subtitle copy beside the inherited film. The
    /// SubtitleChoice::File value is only an opaque cache identity.
    #[cfg(target_os = "linux")]
    pub fn with_text(
        file: std::fs::File,
        facts: &MediaFacts,
        stream: Stream,
        now: &Now,
        text: Option<crate::subtitles::Sidecar>,
    ) -> Result<Self, SessionError> {
        use ferrex_model::playback::plan::SubtitleChoice;
        use std::os::fd::AsRawFd;
        if stream.video.iter().any(|form| {
            matches!(form, VideoForm::Encode(target) if matches!(target.burn.as_ref(),Some(SubtitleChoice::File(_)))) != text.is_some()
        }) {return Err(SessionError::SourceChanged);}
        let script = text
            .map(|contents| contents.stage())
            .transpose()
            .map_err(|_| SessionError::SourceChanged)?;
        let source = Source {
            film: format!("/proc/self/fd/{}", file.as_raw_fd()).into(),
            facts,
            keyframes: None,
            files: Vec::new(),
        };
        if !stream.subtitles.is_empty()
            || stream
                .video
                .iter()
                .any(|form| !matches!(form, VideoForm::Encode(_)))
        {
            return Err(SessionError::SourceChanged);
        }
        Self::create(
            source,
            stream,
            now,
            Some(super::track::VerifiedInput {
                media: file,
                script,
            }),
        )
    }

    fn create(
        source: Source<'_>,
        stream: Stream,
        now: &Now,
        handle: Option<super::track::VerifiedInput>,
    ) -> Result<Self, SessionError> {
        let video = source.facts.main_video();
        let video = video.ok_or(SessionError::SourceChanged)?;
        let routes = stream.video.iter().map(|form| match form {
            VideoForm::Copy => Ok(None),
            VideoForm::Encode(target) => {
                let route = now.choose(video, target);
                route.map(Some).ok_or(SessionError::NoRoute)
            }
        });
        let routes = routes.collect::<Result<_, _>>()?;
        Self::start(source, stream, routes, now, handle)
    }

    /// A stream whose pictures are converted in exactly these ways.
    pub(crate) fn with_routes(
        source: Source<'_>,
        stream: Stream,
        routes: Vec<Option<Route>>,
        now: &Now,
    ) -> Result<Self, SessionError> {
        Self::start(source, stream, routes, now, None)
    }

    fn start(
        source: Source<'_>,
        stream: Stream,
        routes: Vec<Option<Route>>,
        now: &Now,
        handle: Option<super::track::VerifiedInput>,
    ) -> Result<Self, SessionError> {
        let facts = source.facts;
        let start = (facts.start * 1000.0).round() as u64;
        let keyframes = source.keyframes.map(|index| index.moved_back(start));
        let duration = facts.duration.unwrap_or(0.0) * 1000.0;
        let copied = stream.video.contains(&VideoForm::Copy);
        let saved = Saved {
            grid: Grid::new(duration as u64, keyframes.as_ref(), copied),
            heads: vec![None; stream.video.len() + stream.audio.len()],
            routes,
            stream,
        };
        Self::open(source, saved, now, handle)
    }

    /// Goes on with a stream that players already know.
    pub fn restore(
        source: Source<'_>,
        saved: Saved,
        now: &Now,
    ) -> Result<Self, SessionError> {
        Self::open(source, saved, now, None)
    }

    fn open(
        source: Source<'_>,
        saved: Saved,
        now: &Now,
        handle: Option<super::track::VerifiedInput>,
    ) -> Result<Self, SessionError> {
        let Source {
            film: input,
            facts,
            keyframes,
            files,
        } = source;
        let Saved {
            stream,
            grid,
            routes,
            heads,
        } = saved;
        let video = facts.main_video().ok_or(SessionError::SourceChanged)?;
        let film = Arc::new(Film {
            input,
            handle,
            facts: facts.clone(),
            files,
        });
        let texts = stream.subtitles.iter().map(|one| Text::new(&film, one));
        let texts = texts.collect::<Option<Vec<_>>>();
        let texts = texts.ok_or(SessionError::SourceChanged)?;
        let start = (facts.start * 1000.0).round() as u64;
        let keyframes = keyframes.map(|index| index.moved_back(start));
        let features = now.features.clone().ok_or(SessionError::NoTools)?;
        let number = now.routes.stream();
        let setup = Arc::new(Setup {
            stream: number,
            routes: now.routes.clone(),
            features,
            film,
            keyframes: keyframes.clone(),
            grid: grid.clone(),
            one_variant: stream.one_variant,
        });
        let track = |work, n: usize| {
            let given = heads.get(n).copied().flatten();
            Arc::new(Track::new(Arc::clone(&setup), work, given))
        };

        let mut sounds = Vec::new();
        for (n, form) in stream.audio.iter().enumerate() {
            let source = facts.audio.iter().find(|one| one.index == form.track);
            let source = source.ok_or(SessionError::SourceChanged)?;
            let n = stream.video.len() + n;
            sounds.push(sound(source, form, &|work| track(work, n)));
        }
        let sound_rate =
            sounds.iter().map(|sound| sound.bit_rate).max().unwrap_or(0);
        let mut routes = routes.into_iter();
        let mut pictures = Vec::new();
        for (n, form) in stream.video.iter().enumerate() {
            let (work, rendition) = match (form, routes.next().flatten()) {
                (VideoForm::Copy, _) => {
                    copy(video, facts, &grid, keyframes.as_ref())
                }
                (VideoForm::Encode(target), Some(route)) => {
                    encode(video, target, route)
                }
                (VideoForm::Encode(_), None) => {
                    return Err(SessionError::NoRoute);
                }
            };
            pictures.push(Picture {
                track: track(work, n),
                rendition: Rendition {
                    peak: rendition.peak + sound_rate * 11 / 10,
                    average: rendition.average + sound_rate,
                    ..rendition
                },
            });
        }
        Ok(Self {
            number,
            picture: AtomicUsize::new(stream.first),
            stream,
            grid,
            pictures,
            sounds,
            texts,
            near: AtomicUsize::new(0),
        })
    }

    /// What [`Self::restore`] needs. It changes when a player gets a track it
    /// did not have yet.
    pub fn saved(&self) -> Saved {
        let routes = self.pictures.iter().map(|one| match one.track.work() {
            Work::EncodePicture { route, .. } => Some(route.clone()),
            _ => None,
        });
        Saved {
            stream: self.stream.clone(),
            grid: self.grid.clone(),
            routes: routes.collect(),
            heads: self.tracks().map(|track| track.mark()).collect(),
        }
    }

    /// Names it to [`Routes`](crate::hardware::Routes).
    pub fn number(&self) -> u64 {
        self.number
    }

    /// Whether this is such a stream, and in order.
    pub fn is(&self, stream: &Stream) -> bool {
        self.stream == *stream && self.failure().is_none()
    }

    /// Starts making what a player will ask for first when it begins at
    /// `position_ms`.
    pub fn prepare(&self, position_ms: u64) {
        let near = self.grid.piece_at(position_ms);
        self.near.store(near, Ordering::Relaxed);
        if self.stream.one_variant {
            self.tracks().for_each(|track| track.begins_at(near));
        }
        let picture = self.pictures.get(self.stream.first);
        let tracks = picture.map(|one| &one.track).into_iter();
        for track in tracks.chain(self.sounds.first().map(|one| &one.track)) {
            // Whoever asks for the piece gets the error.
            let _ = track.piece(near);
        }
    }

    /// The playlist a player opens. `address` turns an asset's name into what
    /// a playlist refers to.
    pub fn main_playlist(&self, address: &dyn Fn(&str) -> String) -> String {
        let sounds = self.sounds.iter().enumerate().map(|(n, sound)| {
            playlist::SoundEntry {
                label: &sound.source.label,
                codec: &sound.codec,
                channels: sound.channels,
                address: address(&format!("a{n}.m3u8")),
            }
        });
        let texts = self.texts.iter().enumerate();
        let texts = texts.map(|(n, text)| playlist::TextEntry {
            label: &text.label,
            on: self.stream.subtitle == Some(n),
            address: address(&format!("s{n}.m3u8")),
        });
        // A player starts with the first quality it is offered.
        let mut order = (0..self.pictures.len()).collect::<Vec<_>>();
        order.rotate_left(self.stream.first);
        order[1..].sort_unstable();
        let pictures = order.into_iter().map(|n| {
            (&self.pictures[n].rendition, address(&format!("v{n}.m3u8")))
        });
        playlist::main(
            &sounds.collect::<Vec<_>>(),
            &texts.collect::<Vec<_>>(),
            pictures,
            self.stream.one_variant,
        )
    }

    /// Finds an asset by its name in this stream's playlists.
    pub async fn asset(
        &self,
        name: &str,
        address: &(dyn Fn(&str) -> String + Sync),
    ) -> Result<Asset, TrackError> {
        if name == "main.m3u8" {
            // Not every player says what a broken stream answered. Whoever
            // opens it again learns it here.
            return match self.failure() {
                Some(error) => Err(error),
                None => Ok(Asset::Playlist(self.main_playlist(address))),
            };
        }
        let (kind, n, rest) = split(name).ok_or(TrackError::NoSuchPiece)?;
        let prefix = &name[..name.len() - rest.len()];
        let track = match kind {
            b'v' => self.pictures.get(n).map(|one| &one.track),
            b'a' => self.sounds.get(n).map(|one| &one.track),
            b's' => return self.text(n, prefix, rest, address).await,
            _ => None,
        };
        let track = track.ok_or(TrackError::NoSuchPiece)?;
        match rest {
            ".m3u8" => Ok(Asset::Playlist(playlist::track(
                &self.grid,
                Some(address(&format!("{prefix}.mp4"))),
                |n| address(&format!("{prefix}-{n}.m4s")),
            ))),
            ".mp4" => {
                let near = self.near.load(Ordering::Relaxed);
                let Head { bytes, .. } = track.head(near).await?;
                Ok(Asset::Head(bytes))
            }
            _ => {
                let near = piece_number(rest, ".m4s");
                let near = near.ok_or(TrackError::NoSuchPiece)?;
                if let Some(look) = track.look(near).await? {
                    return Ok(Asset::Piece(look));
                }
                let piece = track.piece(near)?;
                self.near.store(near, Ordering::Relaxed);
                if kind == b'v' {
                    self.picture.store(n, Ordering::Relaxed);
                }
                Ok(Asset::Piece(piece))
            }
        }
    }

    async fn text(
        &self,
        n: usize,
        prefix: &str,
        rest: &str,
        address: &(dyn Fn(&str) -> String + Sync),
    ) -> Result<Asset, TrackError> {
        let text = self.texts.get(n).ok_or(TrackError::NoSuchPiece)?;
        if rest == ".m3u8" {
            let piece = |n| address(&format!("{prefix}-{n}.vtt"));
            let list = playlist::track(&self.grid, None, piece);
            return Ok(Asset::Playlist(list));
        }
        let n = piece_number(rest, ".vtt").filter(|n| *n < self.grid.len());
        let n = n.ok_or(TrackError::NoSuchPiece)?;
        Ok(Asset::Text(text.piece(&self.grid, n).await))
    }

    /// Pictures before sounds.
    pub(super) fn tracks(&self) -> impl Iterator<Item = &Arc<Track>> {
        let pictures = self.pictures.iter().map(|one| &one.track);
        pictures.chain(self.sounds.iter().map(|one| &one.track))
    }

    /// Stops what nobody is watching. Whether anything is still kept.
    pub fn rest(&self, stop: Duration, forget: Duration) -> bool {
        // Every track has to be visited.
        self.tracks()
            .fold(false, |any, track| track.rest(stop, forget) || any)
    }

    /// Why a part of the stream last failed.
    pub fn failure(&self) -> Option<TrackError> {
        self.tracks().find_map(|track| track.failure())
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// The picture its player gets now, by its place in the stream's plan.
    pub fn picture(&self) -> usize {
        self.picture.load(Ordering::Relaxed)
    }

    /// How many times faster than the film that picture is being converted,
    /// if it is.
    pub fn speed(&self) -> Option<f64> {
        self.pictures.get(self.picture())?.track.speed()
    }
}

/// The kind of track an asset's name starts with, its number, and the rest.
fn split(name: &str) -> Option<(u8, usize, &str)> {
    let after = name.get(1..)?;
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    let (number, rest) = after.split_at(digits);
    Some((name.as_bytes()[0], number.parse().ok()?, rest))
}

fn piece_number(rest: &str, kind: &str) -> Option<usize> {
    let number = rest.strip_prefix('-')?.strip_suffix(kind)?;
    number.parse().ok()
}

impl Drop for Session {
    fn drop(&mut self) {
        self.tracks().for_each(|track| track.stop());
    }
}

fn sound(
    source: &AudioTrack,
    form: &AudioForm,
    track: &dyn Fn(Work) -> Arc<Track>,
) -> Sound {
    let source = source.clone();
    let (work, codec, channels, bit_rate) = match form.encode {
        None => (
            Work::CopySound {
                track: source.clone(),
            },
            sound_name(&source.codec, source.profile.as_deref()),
            source.channels,
            source.bit_rate.unwrap_or(768_000),
        ),
        Some(target) => (
            Work::EncodeSound {
                track: source.clone(),
                target,
            },
            sound_name(target.codec.name(), None),
            target.channels,
            target.bit_rate.into(),
        ),
    };
    Sound {
        track: track(work),
        source,
        codec,
        channels,
        bit_rate,
    }
}

/// RFC 6381 names of soundtracks.
fn sound_name(codec: &str, profile: Option<&str>) -> String {
    match (codec, profile) {
        ("aac", Some("HE-AAC")) => "mp4a.40.5",
        ("aac", Some("HE-AACv2")) => "mp4a.40.29",
        ("aac", _) => "mp4a.40.2",
        ("ac3", _) => "ac-3",
        ("eac3", _) => "ec-3",
        ("flac", _) => "fLaC",
        ("opus", _) => "Opus",
        ("mp3", _) => "mp4a.40.34",
        ("alac", _) => "alac",
        ("dts", _) => "dtsc",
        (other, _) => other,
    }
    .to_owned()
}

fn copy(
    video: &VideoTrack,
    facts: &MediaFacts,
    grid: &Grid,
    keyframes: Option<&KeyframeIndex>,
) -> (Work, Rendition) {
    let dolby = video.dolby_vision.as_ref();
    // Profile 7's second layer cannot travel in one track.
    let one_layer = dolby.is_some_and(|dolby| dolby.profile == 7);
    let dolby = dolby.map(|dolby| {
        let (profile, compatibility) = match dolby.profile {
            7 => (8, 1),
            profile => (profile, dolby.compatibility),
        };
        let kind = match video.codec.as_str() {
            "h264" => "dva1",
            "av1" => "dav1",
            _ => "dvh1",
        };
        let name = format!("{kind}.{profile:02}.{:02}", dolby.level);
        (name, compatibility)
    });
    let plain = video.codec_string.clone();
    let (codec, supplemental) = match (dolby, plain) {
        // Nothing but Dolby Vision can show it.
        (Some((name, 0)), _) | (Some((name, _)), None) => (name, None),
        (Some((name, compatibility)), Some(plain)) => {
            let brand = match compatibility {
                2 => "db2g",
                4 => "db4h",
                _ => "db1p",
            };
            (plain, Some(format!("{name}/{brand}")))
        }
        (None, plain) => (plain.unwrap_or_default(), None),
    };
    let average = video.bit_rate.or(facts.bit_rate).unwrap_or(0);
    let peak = keyframes
        .map_or(0, |index| index.peak_rate(grid.edges()))
        .max(average);
    let rendition = Rendition {
        width: video.width,
        height: video.height,
        frame_rate: video.frames_per_second(),
        codec,
        supplemental,
        transfer: if video.needs_dolby_vision() {
            Transfer::Pq
        } else {
            video.transfer
        },
        average,
        peak,
    };
    let work = Work::CopyPicture {
        track: video.clone(),
        one_layer,
    };
    (work, rendition)
}

fn encode(
    video: &VideoTrack,
    target: &VideoTarget,
    route: Route,
) -> (Work, Rendition) {
    let level = target.level();
    let codec = match (target.codec, target.bit_depth) {
        (VideoCodec::H264, _) => format!("avc1.6400{level:02X}"),
        (VideoCodec::Hevc, 8) => format!("hvc1.1.6.L{level}.B0"),
        (VideoCodec::Hevc, _) => format!("hvc1.2.4.L{level}.B0"),
    };
    let rendition = Rendition {
        width: target.width,
        height: target.height,
        frame_rate: target.frame_rate.map(|rate| rate.value()),
        codec,
        supplemental: None,
        transfer: target.transfer,
        average: target.bit_rate,
        peak: target.peak_rate(),
    };
    let work = Work::EncodePicture {
        track: video.clone(),
        target: target.clone(),
        route,
    };
    (work, rendition)
}

/// Says in a playlist what brightness range a picture has.
pub(super) fn video_range(transfer: Transfer) -> &'static str {
    match transfer {
        Transfer::Sdr => "SDR",
        Transfer::Pq => "PQ",
        Transfer::Hlg => "HLG",
    }
}
