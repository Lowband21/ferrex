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

use crate::{
    feature::{self, FeatureMethod, FeatureRequest, FeatureRequestError},
    response::{self, ResponseError},
};
use ferrex_api_types::{
    api::types::ApiResponse,
    types::playback::plan::{
        Attempt, Method, Part, Playback, PlaybackRequest, Quality,
        SubtitleDelivery, SubtitleOutput,
    },
};
use serde::Deserialize;
use uuid::Uuid;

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
    plan::SubtitleChoice as FilmSubtitleChoice,
};

#[cfg(test)]
mod tests;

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

/// The same while the server or the connection is away. A server that starts
/// again takes about half a minute.
const ABSENCES: [u64; TRIES] = [0, 2, 5, 10, 15, 15];

/// One film or episode, from the moment it is opened until it is closed.
#[derive(Debug, Clone)]
pub struct FilmPlayback {
    media: Uuid,
    /// Chosen by hand, by its index in the file.
    soundtrack: Option<u32>,
    /// The same, where the player's own menu was not enough.
    subtitle: Option<FilmSubtitleChoice>,
    failed: Vec<Attempt>,
    /// Where playback starts once the server has answered.
    asked_ms: u64,
    current: Option<Current>,
    stop: Option<Stop>,
}

/// What plays now.
#[derive(Debug, Clone)]
struct Current {
    /// Absent if the server never answered.
    session: Option<Uuid>,
    method: Method,
    from_ms: u64,
    start: FilmStart,
}

#[derive(Debug, Clone, Copy)]
struct Stop {
    position_ms: u64,
    times: usize,
}

/// What came of a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilmAnswer {
    Play {
        start: FilmStart,
    },
    /// Nothing on this device can show the film, in whatever form.
    Unplayable {
        /// A sentence for the viewer.
        message: String,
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
    /// One line for the viewer about what is not the original.
    pub note: Option<String>,
    /// Those of what plays, in its order, as far as the server knows them.
    pub soundtracks: Vec<FilmSoundtrack>,
    /// Every subtitle track that can be shown, as far as the server knows.
    pub subtitles: Vec<FilmSubtitle>,
    /// Those that are part of the picture now. No player can hide them.
    pub drawn: Option<FilmSubtitleChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmSoundtrack {
    /// Its index in the file, which stays the same whatever plays.
    pub track: u32,
    /// How the player finds it in a stream. In the original it is the one at
    /// the same place.
    pub name: Option<String>,
    /// The viewer chose it by hand.
    pub chosen: bool,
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
            soundtrack: None,
            subtitle: None,
            failed: Vec::new(),
            asked_ms: 0,
            current: None,
            stop: None,
        })
    }

    /// Asks how to play the film from `position_ms` on. `languages` are those
    /// the viewer chose by hand, for this film or for the one before it.
    pub fn request(
        &mut self,
        device: FilmDevice,
        languages: FilmLanguages,
        position_ms: u64,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.asked_ms = position_ms;
        let path = format!("/api/v1/stream/{}/playback", self.media);
        // Another one that nobody plays only ends unused.
        FeatureRequest::post_read(path, ANSWER_MAX_BYTES).with_body(
            &PlaybackRequest {
                device,
                audio: self.soundtrack,
                subtitle: self.subtitle.clone(),
                kept: languages,
                position: Some(position_ms as f64 / 1000.0),
                quality: Quality::Auto,
                connection: None,
                failed: self.failed.clone(),
                replaces: self.current.as_ref().and_then(|one| one.session),
            },
        )
    }

    /// What to play, from the server's response to the last request.
    pub fn answered(
        &mut self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> FilmAnswer {
        match read(status, retry_after, body) {
            Ok((session, method, start)) => self.play(Current {
                session: Some(session),
                method,
                from_ms: self.asked_ms,
                start,
            }),
            Err(ResponseError::Rejected { status: 422, .. }) => {
                let message = refusal(body);
                FilmAnswer::Unplayable { message }
            }
            Err(_) => self.play_original(is_away(status, None)),
        }
    }

    /// The same without a response: the request was lost, or took longer than
    /// the app wants to wait.
    pub fn unanswered(&mut self) -> FilmAnswer {
        self.play_original(true)
    }

    fn play_original(&mut self, away: bool) -> FilmAnswer {
        let current = self.current.clone().unwrap_or(Current {
            session: None,
            method: Method::Original,
            from_ms: 0,
            start: FilmStart::default(),
        });
        let original = current.start.stream.is_none()
            && self.failed.is_empty()
            && !current.start.draws(self.subtitle.as_ref());
        if !original {
            return FilmAnswer::NoAnswer { away };
        }
        self.play(Current {
            from_ms: self.asked_ms,
            ..current
        })
    }

    fn play(&mut self, mut current: Current) -> FilmAnswer {
        for one in &mut current.start.soundtracks {
            one.chosen = self.soundtrack == Some(one.track);
        }
        let start = current.start.clone();
        self.current = Some(current);
        FilmAnswer::Play { start }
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
        let mut pauses = PAUSES;
        let part = match trouble {
            FilmTrouble::Video => Some(Some(Part::Video)),
            FilmTrouble::Audio => Some(Some(Part::Audio)),
            FilmTrouble::Unknown => Some(None),
            FilmTrouble::Network => {
                pauses = ABSENCES;
                None
            }
            FilmTrouble::Refused {
                status,
                media_error,
            } if is_passing(status, media_error.as_deref()) => {
                pauses = ABSENCES;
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
        let times = near.map_or(0, |stop| stop.times) + 1;
        self.stop = Some(Stop { position_ms, times });
        if times > TRIES || self.failed.len() >= MOST_FAILURES {
            return FilmRecovery::GiveUp;
        }
        let Some(part) = part else {
            return FilmRecovery::Ask {
                after_seconds: pauses[times - 1],
            };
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
    #[serde(default)]
    audio: Vec<Soundtrack>,
}

#[derive(Debug, Deserialize)]
struct Soundtrack {
    index: u32,
}

/// What an answer says to play.
pub(crate) fn read(
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<(Uuid, Method, FilmStart), ResponseError> {
    let answer: Playback<File> =
        response::decode(status, retry_after, body, ANSWER_MAX_BYTES)?;
    if !answer.stream.as_deref().is_none_or(is_query) {
        return Err(ResponseError::Malformed);
    }
    let soundtrack = |track, name| FilmSoundtrack {
        track,
        name,
        chosen: false,
    };
    let soundtracks = if answer.stream.is_some() {
        let tracks = answer.audio.into_iter();
        tracks
            .map(|one| soundtrack(one.track, Some(one.name)))
            .collect()
    } else {
        // The answer names the one to play, and the file has the others too.
        let file = answer.source.map(|source| source.audio);
        let tracks = file.into_iter().flatten();
        tracks.map(|one| soundtrack(one.index, None)).collect()
    };
    let subtitles = answer.subtitles.into_iter().filter_map(subtitle);
    let subtitles = subtitles.collect::<Vec<_>>();
    let mut start = FilmStart {
        player: Some(answer.player),
        stream: answer.stream,
        note: answer.note,
        soundtracks,
        subtitles,
        drawn: None,
    };
    start.drawn = answer
        .subtitle
        .filter(|one| start.stream.is_some() && start.draws(Some(one)));
    Ok((answer.session, answer.method, start))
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

/// The sentence a refusal carries. Unlike other errors it names nothing but
/// formats.
fn refusal(body: &[u8]) -> String {
    let body = serde_json::from_slice::<ApiResponse<serde_json::Value>>(body);
    body.ok()
        .and_then(|body| body.error)
        .filter(|message| feature::present(message, 1024))
        .unwrap_or_else(|| "This device cannot play this video".into())
}
