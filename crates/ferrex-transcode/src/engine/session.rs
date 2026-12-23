//! One converted stream: all of its tracks and the names they go by.

use super::{
    command::Work,
    fragments::Head,
    grid::Grid,
    playlist::{self, Rendition},
    track::{Piece, Setup, Track, TrackError},
};
use crate::{
    hardware::{Now, Route},
    keyframes::KeyframeIndex,
    plan::{AudioForm, Stream, VideoCodec, VideoForm, VideoTarget},
};
use bytes::Bytes;
use ferrex_model::playback::facts::{
    AudioTrack, MediaFacts, Transfer, VideoTrack,
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// A stream one viewer watches.
#[derive(Debug)]
pub struct Session {
    stream: Stream,
    grid: Grid,
    pictures: Vec<Picture>,
    sounds: Vec<Sound>,
    /// The piece asked for last, on any track.
    near: AtomicUsize,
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
}

/// What a stream is made from.
#[derive(Debug)]
pub struct Source<'a> {
    pub path: PathBuf,
    pub facts: &'a MediaFacts,
    pub keyframes: Option<&'a KeyframeIndex>,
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
        Self::with_routes(source, stream, routes, now)
    }

    /// A stream whose pictures are converted in exactly these ways.
    pub(crate) fn with_routes(
        source: Source<'_>,
        stream: Stream,
        routes: Vec<Option<Route>>,
        now: &Now,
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
        Self::restore(source, saved, now)
    }

    /// Goes on with a stream that players already know.
    pub fn restore(
        source: Source<'_>,
        saved: Saved,
        now: &Now,
    ) -> Result<Self, SessionError> {
        let Source {
            path,
            facts,
            keyframes,
        } = source;
        let Saved {
            stream,
            grid,
            routes,
            heads,
        } = saved;
        let video = facts.main_video().ok_or(SessionError::SourceChanged)?;
        let start = (facts.start * 1000.0).round() as u64;
        let keyframes = keyframes.map(|index| index.moved_back(start));
        let features = now.features.clone().ok_or(SessionError::NoTools)?;
        let setup = Arc::new(Setup {
            routes: now.routes.clone(),
            features,
            path,
            container: facts.container.clone(),
            start: facts.start,
            keyframes: keyframes.clone(),
            grid: grid.clone(),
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
            stream,
            grid,
            pictures,
            sounds,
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

    /// Starts making what a player will ask for first when it begins at
    /// `position_ms`.
    pub fn prepare(&self, position_ms: u64) {
        let near = self.grid.piece_at(position_ms);
        self.near.store(near, Ordering::Relaxed);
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
                channels: sound.channels,
                address: address(&format!("a{n}.m3u8")),
            }
        });
        // A player starts with the first quality it is offered.
        let mut order = (0..self.pictures.len()).collect::<Vec<_>>();
        order.rotate_left(self.stream.first);
        order[1..].sort_unstable();
        let pictures = order.into_iter().map(|n| {
            (&self.pictures[n].rendition, address(&format!("v{n}.m3u8")))
        });
        let mut codecs = Vec::new();
        for sound in &self.sounds {
            if !codecs.contains(&sound.codec.as_str()) {
                codecs.push(sound.codec.as_str());
            }
        }
        playlist::main(sounds, pictures, &codecs)
    }

    /// Finds an asset by its name in this stream's playlists.
    pub async fn asset(
        &self,
        name: &str,
        address: &(dyn Fn(&str) -> String + Sync),
    ) -> Result<Asset, TrackError> {
        if name == "main.m3u8" {
            return Ok(Asset::Playlist(self.main_playlist(address)));
        }
        let (track, rest) = self.track(name).ok_or(TrackError::NoSuchPiece)?;
        let prefix = &name[..name.len() - rest.len()];
        match rest {
            ".m3u8" => Ok(Asset::Playlist(playlist::track(
                &self.grid,
                address(&format!("{prefix}.mp4")),
                |n| address(&format!("{prefix}-{n}.m4s")),
            ))),
            ".mp4" => {
                let near = self.near.load(Ordering::Relaxed);
                let Head { bytes, .. } = track.head(near).await?;
                Ok(Asset::Head(bytes))
            }
            _ => {
                let n = rest
                    .strip_prefix('-')
                    .and_then(|rest| rest.strip_suffix(".m4s"))
                    .and_then(|number| number.parse().ok())
                    .ok_or(TrackError::NoSuchPiece)?;
                let piece = track.piece(n)?;
                self.near.store(n, Ordering::Relaxed);
                Ok(Asset::Piece(piece))
            }
        }
    }

    /// The track an asset's name starts with, and the rest of the name.
    fn track<'n>(&self, name: &'n str) -> Option<(&Arc<Track>, &'n str)> {
        let after = name.get(1..)?;
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let number: usize = after[..digits].parse().ok()?;
        let track = match name.as_bytes()[0] {
            b'v' => &self.pictures.get(number)?.track,
            b'a' => &self.sounds.get(number)?.track,
            _ => return None,
        };
        Some((track, &after[digits..]))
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
    let base_layer = dolby.is_some_and(|dolby| dolby.profile == 7);
    let dolby = dolby.filter(|_| !base_layer).map(|dolby| {
        let kind = match video.codec.as_str() {
            "h264" => "dva1",
            "av1" => "dav1",
            _ => "dvh1",
        };
        let name = format!("{kind}.{:02}.{:02}", dolby.profile, dolby.level);
        (name, dolby.compatibility)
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
        base_layer,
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
