//! Playing one film or episode: what an app asks the server, what the answer
//! means for its players, and what to do when a film stops.
//!
//! The app owns the players, the network and the clock. Before a film starts
//! it asks with [`FilmPlayback::request`] and plays what
//! [`FilmPlayback::answered`] returns: the original file wherever a player
//! here can show it, and otherwise a stream the server makes from it. When
//! playback stops with an error, [`FilmPlayback::stopped`] says whether to ask
//! again, and the server then leaves out what did not work.
//!
//! The original does not depend on any of this. Without an answer (an older
//! server, a lost request) it plays as it always did.
//!
//! While a film is open the app also says how it loads. [`FilmPlayback::loading`]
//! notices when a connection is too slow for it, or has recovered, and has the
//! app ask until the server knows.

use crate::{
    feature::{self, FeatureMethod, FeatureRequest, FeatureRequestError},
    response::{self, ResponseError},
};
use ferrex_api_types::{
    api::types::ApiResponse,
    types::playback::{
        names,
        plan::{
            Attempt, AudioOutput, LEAST_BIT_RATE, Method, Part, Playback,
            PlaybackRequest, Reason, ReasonKind, SubtitleDelivery,
            SubtitleOutput, TitleSource,
        },
    },
};
use serde::Deserialize;
use std::{collections::HashMap, mem};
use uuid::Uuid;

pub use connection::{FilmAdvice, FilmLoading};
/// What an app reports about the device it runs on. It goes to the server as
/// it is.
pub use ferrex_api_types::types::playback::{
    defaults::{Kept as FilmLanguages, SubtitleMode as FilmSubtitleMode},
    device::{
        AudioSupport as FilmAudioSupport, Device as FilmDevice, Hdr as FilmHdr,
        Player as FilmPlayer, Screen as FilmScreen,
        StreamSupport as FilmStreamSupport,
        SubtitleFormat as FilmSubtitleFormat, VideoSupport as FilmVideoSupport,
    },
    facts::Chroma as FilmChroma,
    plan::{Quality as FilmQuality, SubtitleChoice as FilmSubtitleChoice},
};

mod connection;
pub mod cues;
mod scale;
#[cfg(test)]
mod tests;

pub use scale::{FilmScale, FilmSpeed, FilmStep};

use connection::{Connection, Load, PATIENCE_MS, Pause, REMEMBER_MS, is_ample};
use scale::Offer;

/// A film with a hundred subtitle tracks takes about 50 KiB.
const ANSWER_MAX_BYTES: usize = 1 << 20;

/// How often one place in a film is tried before the viewer hears of it.
const TRIES: usize = 6;

/// Two stops this close together have the same cause.
const NEAR_MS: u64 = 60_000;

/// A player that got this far from where it began can play the film. Something
/// else stopped it.
const PROVEN_MS: u64 = 60_000;

/// Nothing plays after so many different ways.
const MOST_FAILURES: usize = 12;

/// Seconds to wait before asking for a stream again that keeps ending.
const PAUSES: [u64; TRIES] = [0, 2, 5, 5, 5, 5];

/// The same while the server stumbles.
const STUMBLES: [u64; TRIES] = [0, 2, 5, 10, 15, 15];

/// The same while the server or the connection is away. A server that starts
/// again is back within a minute or so, rarely two.
const ABSENCES: [u64; 14] =
    [0, 2, 5, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10];

/// The first pause before a request that got lost is sent again.
const LOST_PAUSE_MS: u64 = 2_000;

/// Something to choose for [`FilmPlayback::allow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilmDataLimit {
    pub bits_per_second: u64,
    /// The lines of a picture that this is good for.
    pub lines: u32,
}

/// The most that playback may take where data costs money: one for each
/// quality below a 4K film.
pub fn data_limits() -> Vec<FilmDataLimit> {
    let below = [FilmQuality::P1080, FilmQuality::P720, FilmQuality::P480];
    let limits = below.into_iter().filter_map(FilmQuality::limits);
    let limits = limits.map(|limits| FilmDataLimit {
        bits_per_second: limits.bit_rate,
        lines: limits.height,
    });
    limits.collect()
}

/// One film or episode, from the moment it is opened until it is closed.
#[derive(Debug, Clone)]
pub struct FilmPlayback {
    media: Uuid,
    /// The file that the viewer picks among those that can play the title,
    /// until the server has heard of it.
    pick: Option<Uuid>,
    /// Everything that can play the title, as the server last said.
    sources: Vec<FilmSource>,
    /// One of them that would play if the viewer agreed.
    offered: Option<Uuid>,
    /// Others watch along, or a channel says where the film is.
    together: bool,
    /// Chosen by hand, by its index in the file.
    soundtrack: Option<u32>,
    /// The same, where the player's own menu was not enough.
    subtitle: Option<FilmSubtitleChoice>,
    quality: FilmQuality,
    limit: Option<u64>,
    connection: Connection,
    /// How fast the viewer has films play, in percent.
    pace: u32,
    /// What the server last went by. It has to hear of any change, but a
    /// request can get lost, above all while a phone leaves its Wi-Fi.
    settled: Option<Terms>,
    /// When the last request went out, while its answer is not there.
    asked_at: Option<u64>,
    lost: Pause,
    /// What the film takes where nothing limits it, in bits a second.
    most: Option<u64>,
    failed: Vec<Attempt>,
    asked: Asked,
    current: Option<Current>,
    /// What plays has come to a stop. Another request has to get it going.
    stopped: bool,
    busy: bool,
    stop: Option<Stop>,
    /// When the app last said something, by its own clock.
    seen_ms: u64,
}

/// What the server has to make do with, in bits a second of the film.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Terms {
    /// What the connection carries, once that proved too little.
    connection: Option<u64>,
    /// What the viewer allows.
    limit: Option<u64>,
}

/// The last request, as far as its answer depends on it.
#[derive(Debug, Clone, Default)]
struct Asked {
    /// Where playback starts once the server has answered.
    position_ms: u64,
    quality: FilmQuality,
    terms: Terms,
    /// The players that move between qualities by themselves. They get more
    /// than one only while the connection matters.
    adaptive: Vec<String>,
    /// The file that the viewer had picked by then. Its answer says nothing
    /// about one that they picked since.
    pick: Option<Uuid>,
    /// Others watched along by then.
    together: bool,
}

/// What plays now.
#[derive(Debug, Clone)]
pub(crate) struct Current {
    /// Absent if the server never answered.
    pub session: Option<Uuid>,
    pub method: Method,
    /// The one that was asked for.
    quality: FilmQuality,
    /// The server makes nothing of the film right now, although that was
    /// wanted.
    refused: bool,
    /// The viewer allowed that much of it.
    limit: Option<u64>,
    from_ms: u64,
    pub start: FilmStart,
    load: Load,
    offer: Offer,
    pub sources: Vec<FilmSource>,
    /// The file that plays under the address of the film.
    file: Uuid,
    /// The server knew that others watch along when it chose that.
    together: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct Stop {
    position_ms: u64,
    times: usize,
    /// How often the server was away. That says nothing about the film.
    absences: usize,
}

/// What came of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilmAnswer {
    Play {
        start: FilmStart,
        /// It is what plays already. The player goes on.
        same: bool,
    },
    /// Nothing on this device can show the film, in whatever form.
    Unplayable {
        /// A sentence for the viewer.
        message: String,
        /// What plays may not go on either. It takes more than the viewer
        /// allows by now.
        ends: bool,
    },
    /// The server gave no answer, and the original is not worth another try.
    /// Whatever led to the request is still wrong.
    NoAnswer {
        /// The server is not there, and may come back. Otherwise it did
        /// answer, only with nothing of use.
        away: bool,
    },
}

/// What to play.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilmStart {
    /// The player to use, by the app's own name. Absent when the server gave
    /// no answer: then the one the app always used for such a file.
    pub player: Option<String>,
    /// What to add to the address of the original to get the stream made of
    /// it, an HLS playlist. Absent for the original itself.
    pub stream: Option<String>,
    /// What the server did to the film: `Converted to 1080p`. Absent for the
    /// original. The viewer reads [`FilmPlayback::note`].
    pub note: Option<String>,
    /// Those of what plays, in its order, as far as the server knows them.
    pub soundtracks: Vec<FilmSoundtrack>,
    /// Every subtitle track that can be shown, as far as the server knows.
    pub subtitles: Vec<FilmSubtitle>,
    /// Those that are part of the picture now. No player can hide them.
    pub drawn: Option<FilmSubtitleChoice>,
    /// Bits a second the connection carries, once they proved too few. A
    /// player that moves between qualities begins with what fits into it.
    pub connection: Option<u64>,
    /// Everything but the sound, which [`FilmPlayback::details`] adds.
    pub details: Vec<FilmDetail>,
    /// Where to start instead of the place that was asked for, because this is
    /// another cut.
    pub starts_at_ms: Option<u64>,
}

/// One line about what plays, for a viewer who asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmDetail {
    /// `Picture`.
    pub label: String,
    /// `1080p HDR · HEVC · 10 Mb/s`.
    pub value: String,
}

/// A file that can play the title, for the viewer to choose from. All of its
/// words come from the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmSource {
    /// Names it in [`FilmPlayback::pick`].
    pub file: String,
    /// Who has it: `This server`, or somebody who shares it.
    pub name: String,
    /// `Director's cut, 1 h 56 min`, where the title has several. Each goes on
    /// from a place of its own.
    pub cut: Option<String>,
    /// `4K HDR · HEVC · 62 Mb/s`. It can be empty.
    pub about: String,
    /// It is the one that plays.
    pub plays: bool,
    /// Why it cannot play now.
    pub trouble: Option<String>,
}

impl From<TitleSource> for FilmSource {
    fn from(one: TitleSource) -> Self {
        Self {
            file: one.file.to_string(),
            name: one.name,
            cut: one.cut,
            about: one.about,
            plays: one.plays,
            trouble: one.trouble,
        }
    }
}

/// A playable rendition with the original track's identity and role evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmSoundtrack {
    /// Its index in the file, which stays the same whatever plays.
    pub track: u32,
    /// How the player finds it in a stream. In the original it is the one at
    /// the same place.
    pub name: Option<String>,
    /// The viewer chose it by hand.
    pub chosen: bool,
    /// `Dolby Digital Plus 5.1, from DTS-HD MA 7.1`, where the server says.
    pub about: Option<String>,
    /// Language tag from the source file, where available.
    pub language: Option<String>,
    /// Original track title, even when the playlist gives it another name.
    pub title: Option<String>,
    /// The file marks this as a default soundtrack.
    pub is_default: bool,
    /// The source identifies this as commentary.
    pub commentary: bool,
    /// The source identifies this as audio description.
    pub visual_impaired: bool,
    /// Sampled audio matched the default. Absence of a match is inconclusive.
    pub matches_default: bool,
    /// Channel count in what plays, including any server downmix.
    pub channels: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmSubtitle {
    pub choice: FilmSubtitleChoice,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    /// Only for lines in a language the soundtrack does not explain.
    pub forced: bool,
    pub hearing_impaired: bool,
    pub commentary: bool,
    pub source: FilmSubtitleSource,
}

/// How subtitles get on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilmSubtitleSource {
    /// The player finds them in what it plays: in a stream under this name,
    /// and in the original among its tracks.
    Player { name: Option<String> },
    /// The app loads them beside the picture. The address is what to add to
    /// that of the original.
    File {
        address: String,
        format: FilmSubtitleFormat,
    },
    /// The server has to draw them into the picture.
    Server,
}

/// Why playback stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilmTrouble {
    /// No decoder takes the picture, or the decoder gave up.
    Video,
    /// The same with the sound.
    Audio,
    /// The player cannot open the file, or does not know what is wrong.
    Unknown,
    /// Nothing came back from the server.
    Network,
    /// The server refused something the player asked for.
    Refused {
        status: u16,
        /// Its `X-Media-Error` header.
        media_error: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilmRecovery {
    /// Send another [`FilmPlayback::request`] after so many seconds.
    Ask { after_seconds: u64 },
    /// The viewer has to know what the player reported.
    GiveUp,
}

impl FilmPlayback {
    pub fn new(media_id: &str) -> Result<Self, FeatureRequestError> {
        Ok(Self {
            media: feature::id(media_id)?,
            pick: None,
            sources: Vec::new(),
            offered: None,
            together: false,
            soundtrack: None,
            subtitle: None,
            quality: FilmQuality::Auto,
            limit: None,
            connection: Connection::default(),
            pace: 100,
            settled: None,
            asked_at: None,
            lost: Pause::default(),
            most: None,
            failed: Vec::new(),
            asked: Asked::default(),
            current: None,
            stopped: false,
            busy: false,
            stop: None,
            seen_ms: 0,
        })
    }

    /// Another film, opened after this one.
    pub fn next(
        &self,
        now_ms: u64,
        media_id: &str,
    ) -> Result<Self, FeatureRequestError> {
        let mut next = Self::new(media_id)?;
        next.seen_ms = now_ms;
        next.together = self.together;
        next.limit = self.limit;
        if now_ms.saturating_sub(self.seen_ms) < REMEMBER_MS {
            next.quality = self.quality;
            next.connection = self.connection.kept();
        }
        Ok(next)
    }

    /// Asks how to play the film from `position_ms` on. `languages` are those
    /// the viewer chose by hand, for this film or for the one before it.
    pub fn request(
        &mut self,
        device: FilmDevice,
        languages: FilmLanguages,
        position_ms: u64,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        let adapts = |player: &&FilmPlayer| {
            player.stream.as_ref().is_some_and(|stream| stream.adaptive)
        };
        let adaptive = device.players.iter().filter(adapts);
        let adaptive = adaptive.map(|player| player.name.clone());
        let terms = self.terms();
        self.asked_at = Some(self.seen_ms);
        self.asked = Asked {
            position_ms,
            quality: self.quality,
            terms,
            adaptive: adaptive.filter(|_| terms != Terms::default()).collect(),
            pick: self.pick,
            together: self.together,
        };
        let picks = self.pick.is_some();
        let path = format!("/api/v1/stream/{}/playback", self.media);
        // Another one that nobody plays only ends unused.
        FeatureRequest::post_read(path, ANSWER_MAX_BYTES).with_body(
            &PlaybackRequest {
                device,
                audio: self.soundtrack.filter(|_| !picks),
                subtitle: self.subtitle.clone().filter(|_| !picks),
                kept: languages,
                position: Some(position_ms as f64 / 1000.0),
                quality: self.quality,
                connection: terms.connection,
                limit: terms.limit,
                failed: if picks { vec![] } else { self.failed.clone() },
                replaces: self.current.as_ref().and_then(|one| one.session),
                still_playing: self.current.is_some() && !self.stopped,
                pick: self.pick,
                together: self.together,
            },
        )
    }

    /// Everything that can play the title, or nothing if that is one file. The
    /// server says so with every answer, even if nothing plays.
    pub fn sources(&self) -> &[FilmSource] {
        if self.together { &[] } else { &self.sources }
    }

    /// Others watch along, as in a party, or a channel says where the film
    /// is. Then the title's own cut plays at the place that the app asks for,
    /// whatever the viewer picked for themselves, and there is nothing to
    /// pick. Returns whether the film has to be asked for again, because
    /// something else plays.
    pub fn watch_together(&mut self, together: bool) -> bool {
        self.together = together;
        if together {
            self.pick = None;
            self.offered = None;
        }
        together && !self.plays_own_file()
    }

    /// The file that plays, or the one that the app asked for while nothing
    /// does. The same address can bring another one after an answer: then its
    /// tracks count anew, and the player has to load it again.
    pub fn file(&self) -> String {
        let current = self.current.as_ref();
        current
            .map_or(self.media, |current| current.file)
            .to_string()
    }

    /// Whether the file that the app asked for is the one that plays. What is
    /// known about its openings and credits says nothing about another one.
    pub fn plays_own_file(&self) -> bool {
        let current = self.current.as_ref();
        current.is_none_or(|current| current.file == self.media)
    }

    /// Others watch along by now, and the server chose what plays without
    /// knowing that.
    fn is_apart(&self) -> bool {
        let current = self.current.as_ref();
        self.together
            && current.is_some_and(|current| {
                !current.together && current.file != self.media
            })
    }

    /// The file that would play if the viewer agreed, after a
    /// [`FilmAnswer::Unplayable`] whose message says how it differs.
    pub fn offered(&self) -> Option<String> {
        self.offered.map(|file| file.to_string())
    }

    /// The viewer picks another file that can play the title, by its `file` in
    /// [`FilmPlayback::sources`]. The server hears of it with the next
    /// request, and remembers it. Nobody picks for others who watch along.
    pub fn pick(&mut self, file: &str) -> Result<(), FeatureRequestError> {
        self.pick = Some(feature::id(file)?).filter(|_| !self.together);
        Ok(())
    }

    /// Another file counts its tracks anew, and what this device could not do
    /// with one says nothing about the other.
    fn begin_file(&mut self) {
        self.soundtrack = None;
        self.subtitle = None;
        self.failed.clear();
        self.stop = None;
        self.most = None;
    }

    /// What to play, from the server's response to the last request.
    pub fn answered(
        &mut self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> FilmAnswer {
        self.asked_at = None;
        self.busy = false;
        match read(status, retry_after, body) {
            Ok(mut current) => {
                self.heard_pick();
                self.offered = None;
                self.sources = mem::take(&mut current.sources);
                let plays = self.sources.iter().find(|one| one.plays);
                let plays = plays.and_then(|one| feature::id(&one.file).ok());
                current.file = plays.unwrap_or(self.media);
                current.together = self.asked.together;
                match &self.current {
                    // The app knows better than the server where it is in the
                    // file that plays.
                    Some(old) if old.file == current.file => {
                        current.start.starts_at_ms = None;
                    }
                    Some(_) => self.begin_file(),
                    None => {}
                }
                let Asked { quality, terms, .. } = self.asked;
                let from_ms = self.asked.position_ms;
                current.from_ms = current.start.starts_at_ms.unwrap_or(from_ms);
                current.quality = if current.refused {
                    self.give_up_quality()
                } else {
                    quality
                };
                current.limit = terms.limit;
                let player = current.start.player.as_ref();
                let mut adaptive = self.asked.adaptive.iter();
                current.load.adapts = current.method == Method::VideoConverted
                    && adaptive.any(|name| Some(name) == player);
                let full = [FilmQuality::Auto, FilmQuality::Original];
                if terms == Terms::default() && full.contains(&quality) {
                    self.most = current.load.now;
                }
                current.load.most = self.most.or(current.load.most);
                let answer = self.play(current);
                self.settle(matches!(
                    answer,
                    FilmAnswer::Play { same: true, .. }
                ));
                answer
            }
            Err(ResponseError::Rejected { status: 422, .. }) => {
                let current = self.current.as_ref().filter(|_| !self.stopped);
                let is_tighter = current.is_some_and(|current| {
                    is_tighter(self.asked.terms.limit, current.limit)
                });
                // Nobody goes on with another cut than those they watch with.
                let ends = is_tighter || self.asked.together && self.is_apart();
                self.keep_quality();
                self.settle(true);
                self.stopped |= ends;
                self.heard_pick();
                let Refusal {
                    message,
                    busy,
                    offer,
                    sources,
                } = refusal(body);
                self.busy = busy;
                self.offered = offer.filter(|_| !self.together);
                let current = self.current.as_ref().filter(|_| !self.stopped);
                match current {
                    // What plays goes on, and it is still one of them.
                    Some(current) => {
                        if !sources.is_empty() {
                            self.sources = sources;
                        }
                        let plays = current.file.to_string();
                        for one in &mut self.sources {
                            one.plays = one.file == plays;
                        }
                    }
                    None => self.sources = sources,
                }
                FilmAnswer::Unplayable { message, ends }
            }
            Err(_) => {
                let again = status == 401 || is_passing(status, None);
                if again || self.is_apart() {
                    self.lost.begin(self.seen_ms, LOST_PAUSE_MS);
                } else {
                    // It does not know the question.
                    self.settle(true);
                }
                self.play_original(is_away(status, None))
            }
        }
    }

    /// The same without a response: the request was lost, or took longer than
    /// the app wants to wait.
    pub fn unanswered(&mut self) -> FilmAnswer {
        self.asked_at = None;
        self.busy = false;
        self.lost.begin(self.seen_ms, LOST_PAUSE_MS);
        self.play_original(true)
    }

    fn terms(&self) -> Terms {
        let pace = u64::from(self.pace);
        let limit = self.limit;
        let speed = self.connection.speed.map(|speed| speed * 100 / pace);
        Terms {
            // It does not matter where it carries all that the viewer allows.
            connection: speed.filter(|speed| {
                limit.is_none_or(|limit| !is_ample(*speed, limit))
            }),
            limit,
        }
    }

    /// The server has answered. `same` when nothing changes.
    fn settle(&mut self, same: bool) {
        self.settled = Some(self.asked.terms);
        self.lost = Pause::default();
        self.connection.answered(self.seen_ms, same);
    }

    fn is_settled(&self) -> bool {
        !self.connection.fell_short && self.settled == Some(self.terms())
    }

    fn play_original(&mut self, away: bool) -> FilmAnswer {
        let goes_on = self.current.is_some() && !self.stopped;
        if self.heard_pick() && goes_on {
            // What plays is not what the viewer picked.
            self.keep_quality();
            return FilmAnswer::NoAnswer { away };
        }
        let mut current = self.current.clone().unwrap_or(Current {
            session: None,
            method: Method::Original,
            quality: self.asked.quality,
            refused: false,
            limit: None,
            from_ms: 0,
            start: FilmStart::default(),
            load: Load::default(),
            offer: Offer::default(),
            sources: Vec::new(),
            file: self.media,
            together: false,
        });
        current.start.starts_at_ms = None;
        let original = current.start.stream.is_none()
            && self.failed.is_empty()
            && current.quality == self.asked.quality
            && !current.start.draws(self.subtitle.as_ref());
        if !original {
            self.keep_quality();
            return FilmAnswer::NoAnswer { away };
        }
        self.play(Current {
            from_ms: self.asked.position_ms,
            ..current
        })
    }

    /// The server did not do what was asked. A film that goes on all the same
    /// stays as it was chosen before.
    fn keep_quality(&mut self) {
        // The viewer can have chosen another one since.
        if self.quality == self.asked.quality {
            self.go_back();
        }
    }

    /// The pick of the last request is over, whatever came of it. Returns
    /// whether there was one.
    fn heard_pick(&mut self) -> bool {
        let asked = self.asked.pick.take();
        if self.pick == asked {
            self.pick = None;
        }
        asked.is_some()
    }

    /// The server cannot make the film any smaller now. The viewer can choose
    /// that again later, so it does not count as chosen. Returns what does.
    fn give_up_quality(&mut self) -> FilmQuality {
        let asked = self.asked.quality;
        if asked.limits().is_none() {
            return asked;
        }
        let current = self.current.as_ref().filter(|_| !self.stopped);
        let before = match current {
            Some(current) if current.quality == FilmQuality::Original => {
                FilmQuality::Original
            }
            _ => FilmQuality::Auto,
        };
        if self.quality == asked {
            self.quality = before;
        }
        before
    }

    fn play(&mut self, mut current: Current) -> FilmAnswer {
        current.start.connection = self.connection.speed;
        for one in &mut current.start.soundtracks {
            one.chosen = self.soundtrack == Some(one.track);
        }
        let start = current.start.clone();
        let old = self.current.take().filter(|_| !self.stopped);
        let old = old.filter(|old| {
            // Without an answer the app chose the player.
            let player =
                old.start.player.is_none() || old.start.player == start.player;
            player
                && old.start.stream == start.stream
                && old.file == current.file
        });
        let same = old.is_some();
        if let Some(old) = old {
            current.from_ms = old.from_ms;
        }
        self.current = Some(current);
        self.stopped = false;
        FilmAnswer::Play { start, same }
    }

    /// How the film loads, about once a second while it should play. `now_ms`
    /// is a clock that never goes back.
    pub fn loading(&mut self, now_ms: u64, loading: FilmLoading) -> FilmAdvice {
        self.seen_ms = now_ms;
        if let Some(pace) = loading.pace {
            // Players also change it a little to keep up with others.
            self.pace = (pace.saturating_add(12) / 25 * 25).max(100);
        }
        let asks = self.asked_at.is_some_and(|at| now_ms < at + PATIENCE_MS);
        if asks || self.current.is_none() || self.stopped {
            return FilmAdvice::GoOn;
        }
        let is_left_over = self.pick.is_some() || self.is_apart();
        if is_left_over && self.lost.is_over(now_ms) {
            // It came too late for the last request, or that got lost.
            return FilmAdvice::Ask;
        }
        let load = self.load();
        if self.quality == FilmQuality::Auto
            && self.is_settled()
            && let Some(advice) = self.connection.look(now_ms, loading, load)
        {
            return advice;
        }
        if self.is_settled() || !self.lost.is_over(now_ms) {
            return FilmAdvice::GoOn;
        }
        FilmAdvice::Ask
    }

    fn load(&self) -> Load {
        let load = self.current.as_ref().map(|current| current.load);
        let limit = self.limit;
        let load = load.unwrap_or_default();
        Load { limit, ..load }.at(self.pace)
    }

    /// What came of [`FilmAdvice::Measure`]: so many bytes of the original in
    /// this time, or none. Returns whether to send another request. Otherwise
    /// [`Self::loading`] says when.
    pub fn measured(&mut self, now_ms: u64, bytes: u64, ms: u64) -> bool {
        let load = self.load();
        self.connection.measured(now_ms, bytes, ms, load);
        self.asked_at.is_none() && !self.stopped && !self.is_settled()
    }

    /// The most bits a second the viewer allows on the connection in use.
    /// [`Self::loading`] says when the server has to know.
    pub fn allow(&mut self, limit: Option<u64>) {
        let before = mem::replace(&mut self.limit, limit);
        self.quality = still_chosen(self.quality, before, limit);
    }

    /// The device is on another network now. What the last one carried says
    /// nothing about it.
    pub fn moved(&mut self) {
        self.connection = Connection::default();
    }

    /// The viewer chose how much of the film to get. Returns whether to send
    /// another request. If that comes to nothing while the film goes on, the
    /// choice is void.
    pub fn choose_quality(&mut self, quality: FilmQuality) -> bool {
        let old = mem::replace(&mut self.quality, quality);
        let Some(current) = &self.current else {
            return false;
        };
        let again = quality == FilmQuality::Original
            && current.method == Method::VideoConverted;
        if again {
            // It may have failed here. They want to see for themselves.
            self.failed
                .retain(|one| one.method == Method::VideoConverted);
            self.stop = None;
        }
        old != quality || again
    }

    /// The app has given up on the last request, or could not even send it, and
    /// the film goes on. What the viewer chose since is void.
    pub fn kept(&mut self) {
        self.pick = None;
        self.go_back();
    }

    fn go_back(&mut self) {
        if let Some(current) = &self.current
            && !self.stopped
        {
            self.quality =
                still_chosen(current.quality, current.limit, self.limit);
        }
    }

    pub fn quality(&self) -> FilmQuality {
        self.quality
    }

    /// Whether the original picture plays because the viewer chose it. It then
    /// stays, even where the device does not keep up with it.
    pub fn insists(&self) -> bool {
        let current = self.current.as_ref();
        self.quality == FilmQuality::Original
            && current.is_some_and(|one| one.method != Method::VideoConverted)
    }

    /// What the server last said to play.
    pub fn plays(&self) -> Option<&FilmStart> {
        self.current.as_ref().map(|current| &current.start)
    }

    /// A few words about how the film plays. None for the original, as long as
    /// anything gets through in time.
    pub fn note(&self) -> Option<String> {
        if self.too_slow() {
            return Some("Connection too slow".into());
        }
        self.plays()?.note.clone()
    }

    /// Whether the connection was last seen to carry less than the least that
    /// a server makes of a film. Nobody looks once the viewer has chosen.
    pub fn too_slow(&self) -> bool {
        let seen = self.connection.seen(self.seen_ms);
        self.quality == FilmQuality::Auto
            && seen.is_some_and(|speed| speed < LEAST_BIT_RATE)
    }

    /// Whether the server refused the film only because it has too much to do.
    /// Another try may succeed.
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// The qualities to choose from, if there is another than the one that
    /// plays. `size` is that of the picture on the screen, and `speed` the
    /// bits a second that the app itself has seen the connection carry.
    pub fn scale(
        &self,
        size: Option<(u32, u32)>,
        speed: Option<u64>,
    ) -> Option<FilmScale> {
        let speed = self.connection.seen(self.seen_ms).or(speed);
        let current = self.current.as_ref()?;
        current.offer.scale(size, speed, self.quality)
    }

    /// What there is to know about what plays with this soundtrack, by its
    /// index in the file. Without one it is the one that plays first.
    pub fn details(&self, soundtrack: Option<u32>) -> Vec<FilmDetail> {
        let Some(current) = &self.current else {
            return Vec::new();
        };
        let start = &current.start;
        let mut details = start.details.clone();
        let mut sounds = start.soundtracks.iter();
        let sound = match soundtrack {
            Some(track) => sounds.find(|one| one.track == track),
            None => sounds.find(|one| one.about.is_some()),
        };
        if let Some(value) = sound.and_then(|one| one.about.clone()) {
            // Below what is said about the picture.
            let about_the_picture = |one: &&FilmDetail| {
                ["Original", "Picture"].contains(&&*one.label)
            };
            let above = details.iter().take_while(about_the_picture).count();
            let label = "Sound".to_owned();
            details.insert(above, FilmDetail { label, value });
        }
        details
    }

    /// Playback stopped at `position_ms` in `player`, by the app's own name
    /// for it.
    pub fn stopped(
        &mut self,
        player: &str,
        trouble: FilmTrouble,
        position_ms: u64,
    ) -> FilmRecovery {
        let Some(current) = &self.current else {
            return FilmRecovery::GiveUp;
        };
        self.stopped = true;
        let mut pauses = PAUSES;
        let away = match &trouble {
            FilmTrouble::Network => true,
            FilmTrouble::Refused {
                status,
                media_error,
            } => is_away(*status, media_error.as_deref()),
            _ => false,
        };
        let part = match trouble {
            FilmTrouble::Video => Some(Some(Part::Video)),
            FilmTrouble::Audio => Some(Some(Part::Audio)),
            FilmTrouble::Unknown => Some(None),
            FilmTrouble::Network => None,
            FilmTrouble::Refused {
                status,
                media_error,
            } if is_passing(status, media_error.as_deref()) => {
                pauses = STUMBLES;
                None
            }
            FilmTrouble::Refused {
                status,
                media_error,
            } => {
                let stream = current.start.stream.is_some();
                if !stream || !remade(status, media_error.as_deref()) {
                    return FilmRecovery::GiveUp;
                }
                None
            }
        };
        let near = self
            .stop
            .filter(|stop| stop.position_ms.abs_diff(position_ms) < NEAR_MS);
        let mut stop = near.unwrap_or_default();
        stop.position_ms = position_ms;
        let (times, pauses) = if away {
            stop.absences += 1;
            (stop.absences, &ABSENCES[..])
        } else {
            stop.times += 1;
            (stop.times, &pauses[..])
        };
        self.stop = Some(stop);
        let Some(&after_seconds) = pauses
            .get(times - 1)
            .filter(|_| self.failed.len() < MOST_FAILURES)
        else {
            return FilmRecovery::GiveUp;
        };
        let Some(part) = part else {
            return FilmRecovery::Ask { after_seconds };
        };
        let proven = position_ms.abs_diff(current.from_ms) >= PROVEN_MS;
        if times > 1 || !proven {
            self.failed.push(Attempt {
                player: player.to_owned(),
                method: current.method,
                part,
            });
        }
        FilmRecovery::Ask { after_seconds: 0 }
    }

    /// It went on by itself after all.
    pub fn went_on(&mut self) {
        self.stopped = false;
    }

    /// The viewer wants it tried again. Whatever went wrong may be over by now,
    /// so the next request rules nothing out.
    pub fn start_over(&mut self) {
        self.failed.clear();
        self.stop = None;
    }

    /// The viewer chose one of [`FilmStart::soundtracks`], by its index in the
    /// file. Without one they switched to a track the server did not name; its
    /// language belongs into the next request.
    pub fn choose_soundtrack(&mut self, track: Option<u32>) {
        self.soundtrack = track;
    }

    pub fn soundtrack(&self) -> Option<u32> {
        self.soundtrack
    }

    /// The viewer chose one of [`FilmStart::subtitles`], or none of them.
    /// Without a choice they switched to a track the server did not name; its
    /// language belongs into the next request. Returns whether that takes a
    /// request. If not, the player can do it.
    pub fn choose_subtitle(
        &mut self,
        choice: Option<FilmSubtitleChoice>,
    ) -> bool {
        let start = self.current.as_ref().map(|one| &one.start);
        let asks = start.is_some_and(|start| match &start.drawn {
            Some(drawn) => choice.as_ref() != Some(drawn),
            None => start.draws(choice.as_ref()),
        });
        self.subtitle = choice;
        asks
    }

    pub fn subtitle(&self) -> Option<&FilmSubtitleChoice> {
        self.subtitle.as_ref()
    }

    /// Cues for the physical file require the original presentation clock.
    /// A fallback without an accepted plan has no session to bind them to.
    pub fn original_session(&self) -> Option<Uuid> {
        self.current
            .as_ref()
            .filter(|plan| plan.method == Method::Original && !self.stopped)?
            .session
    }

    /// The viewer has left: what to tell the server, which can then stop its
    /// work at once. Nothing depends on the response. Absent when there is
    /// nothing to end.
    pub fn closed(&self) -> Option<FeatureRequest> {
        let session = self.current.as_ref()?.session?;
        let path = format!("/api/v1/stream/{}/playback/{session}", self.media);
        let small = response::ERROR_BODY_MAX_BYTES;
        Some(FeatureRequest::new(FeatureMethod::Delete, path, small))
    }
}

impl FilmStart {
    /// Whether these subtitles need the server to draw them.
    fn draws(&self, choice: Option<&FilmSubtitleChoice>) -> bool {
        self.subtitles.iter().any(|one| {
            choice == Some(&one.choice)
                && one.source == FilmSubtitleSource::Server
        })
    }
}

fn is_tighter(limit: Option<u64>, before: Option<u64>) -> bool {
    limit.is_some_and(|limit| before.is_none_or(|before| limit < before))
}

/// What is left of a quality chosen under one limit once there is another.
/// Where data costs nothing the viewer did not mean to spend it elsewhere.
fn still_chosen(
    quality: FilmQuality,
    before: Option<u64>,
    limit: Option<u64>,
) -> FilmQuality {
    let takes = quality.limits().map(|limits| limits.bit_rate);
    let fits = takes
        .zip(limit)
        .is_some_and(|(takes, limit)| takes <= limit);
    if is_tighter(limit, before) && !fits {
        FilmQuality::Auto
    } else {
        quality
    }
}

/// Whether a proxy, or the app's own connection, answered in place of a server
/// that is not there.
fn is_away(status: u16, media_error: Option<&str>) -> bool {
    media_error.is_none() && matches!(status, 502..=504)
}

/// Whether a refusal says nothing about the film. The server may have been
/// unable to reach its own database, or a proxy to reach the server.
fn is_passing(status: u16, media_error: Option<&str>) -> bool {
    match media_error {
        Some(error) => error == "internal",
        None => matches!(status, 408 | 429 | 500..=599),
    }
}

/// Whether the server makes the stream again when it is asked to.
fn remade(status: u16, media_error: Option<&str>) -> bool {
    match media_error {
        Some(error) => matches!(
            error,
            "playback-ended" | "conversion-changed" | "conversion-failed"
        ),
        // A part that a newer server calls something else.
        None => status == 404,
    }
}

/// What apps read about the file itself.
#[derive(Debug, Deserialize)]
struct File {
    bit_rate: Option<u64>,
    #[serde(default)]
    video: Vec<Picture>,
    #[serde(default)]
    audio: Vec<Soundtrack>,
}

#[derive(Debug, Deserialize)]
struct Picture {
    width: u32,
    height: u32,
}

#[derive(Debug, Default, Deserialize)]
struct Soundtrack {
    index: u32,
    channels: Option<u16>,
    #[serde(default)]
    matches_default: bool,
    #[serde(flatten)]
    label: ferrex_api_types::types::playback::facts::Label,
}

/// A stream can reorder, omit or convert tracks. Keep its own names and
/// channel counts, joining original roles only by the source index.
fn soundtracks(
    source: Vec<Soundtrack>,
    output: Vec<AudioOutput>,
    streaming: bool,
) -> Vec<FilmSoundtrack> {
    let project = |one: Soundtrack, playing: Option<AudioOutput>| {
        let label = one.label;
        let channels =
            playing.as_ref().map(|item| item.channels).or(one.channels);
        let (name, about) = match playing {
            Some(item) => (streaming.then_some(item.name), Some(item.about)),
            None => (None, None),
        };
        FilmSoundtrack {
            track: one.index,
            name,
            chosen: false,
            about: about.filter(|line| !line.is_empty()),
            language: label.language,
            title: label.title,
            is_default: label.default,
            commentary: label.commentary,
            visual_impaired: label.visual_impaired,
            matches_default: one.matches_default,
            channels,
        }
    };
    if streaming {
        let mut known: HashMap<_, _> =
            source.into_iter().map(|t| (t.index, t)).collect();
        output
            .into_iter()
            .map(|item| {
                let one =
                    known.remove(&item.track).unwrap_or_else(|| Soundtrack {
                        index: item.track,
                        ..Default::default()
                    });
                project(one, Some(item))
            })
            .collect()
    } else {
        let mut playing: HashMap<_, _> =
            output.into_iter().map(|t| (t.track, t)).collect();
        source
            .into_iter()
            .map(|one| {
                let here = playing.remove(&one.index);
                project(one, here)
            })
            .collect()
    }
}

/// What an answer says to play.
pub(crate) fn read(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<Current, ResponseError> {
    let answer: Playback<File> =
        response::decode(status, retry_after, body, ANSWER_MAX_BYTES)?;
    if !answer.stream.as_deref().is_none_or(is_query) {
        return Err(ResponseError::Malformed);
    }
    let file = answer.source.as_ref();
    let original = file.and_then(|file| file.bit_rate);
    let picture = file.and_then(|file| file.video.first());
    let refused = answer.method != Method::VideoConverted
        && answer.reasons.iter().any(|one| {
            matches!(
                one.kind,
                ReasonKind::ServerSpeed
                    | ReasonKind::ServerBusy
                    | ReasonKind::ServerOff
            )
        });
    let video = answer.video.filter(|video| !video.original);
    let load = Load {
        // Sound takes about a tenth of the picture.
        now: match &video {
            Some(video) => video.bit_rate.map(|rate| rate / 10 * 11),
            None => original,
        },
        most: original,
        limit: None,
        made: answer.stream.is_some(),
        adapts: false,
    };
    let made = video.map(|video| (video.width, video.height));
    let offer = Offer {
        qualities: answer.qualities,
        original: answer.original,
        height: picture.map(|one| names::lines((one.width, one.height))),
        bit_rate: original,
        lines: made.map(names::lines),
    };
    let source = answer.source.map(|file| file.audio).unwrap_or_default();
    let soundtracks =
        soundtracks(source, answer.audio, answer.stream.is_some());
    let details = answer.details.into_iter().map(|one| FilmDetail {
        label: one.label,
        value: one.value,
    });
    let subtitles = answer.subtitles.into_iter().filter_map(subtitle);
    let subtitles = subtitles.collect::<Vec<_>>();
    let mut start = FilmStart {
        player: Some(answer.player),
        stream: answer.stream,
        note: answer.note,
        soundtracks,
        subtitles,
        details: details.collect(),
        starts_at_ms: answer.starts_at.and_then(milliseconds),
        ..FilmStart::default()
    };
    start.drawn = answer
        .subtitle
        .filter(|one| start.stream.is_some() && start.draws(Some(one)));
    Ok(Current {
        session: Some(answer.session),
        method: answer.method,
        quality: FilmQuality::Auto,
        refused,
        limit: None,
        from_ms: 0,
        start,
        load,
        offer,
        sources: answer.sources.into_iter().map(Into::into).collect(),
        file: Uuid::nil(),
        together: false,
    })
}

fn subtitle(output: SubtitleOutput) -> Option<FilmSubtitle> {
    let source = match output.delivery {
        SubtitleDelivery::Player { name } => {
            FilmSubtitleSource::Player { name }
        }
        SubtitleDelivery::File { address, format }
            if is_query(&address) && format != FilmSubtitleFormat::Unknown =>
        {
            FilmSubtitleSource::File { address, format }
        }
        SubtitleDelivery::Server => FilmSubtitleSource::Server,
        SubtitleDelivery::File { .. } | SubtitleDelivery::Unknown => {
            return None;
        }
    };
    let label = output.label;
    Some(FilmSubtitle {
        choice: output.choice,
        language: label.language,
        title: label.title,
        is_default: label.default,
        forced: label.forced,
        hearing_impaired: label.hearing_impaired,
        commentary: label.commentary,
        source,
    })
}

/// Whatever the server names is a part of the film that was asked for, never
/// another address: the app adds the viewer's credential to it.
fn is_query(address: &str) -> bool {
    address.starts_with('?')
        && address
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'#')
}

/// The sentence a refusal carries, and whether the server is only busy. Unlike
/// other errors it names nothing but formats.
struct Refusal {
    message: String,
    busy: bool,
    offer: Option<Uuid>,
    sources: Vec<FilmSource>,
}

fn refusal(body: &[u8]) -> Refusal {
    let body = serde_json::from_slice::<ApiResponse<serde_json::Value>>(body);
    let (error, data) = body.map_or((None, None), |it| (it.error, it.data));
    let part = |name| data.as_ref().and_then(|data| data.get(name));
    let reasons = part("reasons");
    let reasons = reasons.and_then(|it| Vec::<Reason>::deserialize(it).ok());
    let busy = |one: &Reason| one.kind == ReasonKind::ServerBusy;
    let sources = part("sources");
    let sources =
        sources.and_then(|it| Vec::<TitleSource>::deserialize(it).ok());
    let sources = sources.unwrap_or_default().into_iter().map(Into::into);
    let offer = part("offer").and_then(|it| Uuid::deserialize(it).ok());
    let message = error
        .filter(|message| feature::present(message, 1024))
        .unwrap_or_else(|| "This device cannot play this video".into());
    Refusal {
        message,
        busy: reasons.is_some_and(|all| all.iter().any(busy)),
        offer,
        sources: sources.collect(),
    }
}

/// Seconds as the server says them.
fn milliseconds(seconds: f64) -> Option<u64> {
    let is_known = seconds.is_finite() && (0.0..=1e7).contains(&seconds);
    is_known.then(|| (seconds * 1000.0).round() as u64)
}
