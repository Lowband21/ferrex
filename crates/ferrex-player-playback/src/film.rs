//! Asks the server how to play a film: when it opens, and again when mpv does
//! not get on with it.
//!
//! [`FilmPlayback`] knows what to ask and what the answers mean. This module
//! sends the requests, makes sources for mpv from the answers, and looks into
//! what mpv cannot tell: whether an early end is one, and why nothing arrives.

use crate::{
    contract::{PlaybackSource, TrackPreferenceIntent},
    diagnostics::redact_playback_url,
};
use ferrex_client_core::playback::{
    FilmAnswer, FilmAudioSupport, FilmChroma, FilmDevice, FilmHdr,
    FilmLanguages, FilmPlayback, FilmPlayer, FilmRecovery, FilmScreen,
    FilmStart, FilmStreamSupport, FilmSubtitleChoice, FilmSubtitleFormat,
    FilmSubtitleSource, FilmTrouble, FilmVideoSupport,
};
use ferrex_player_api::services::api::{ApiService, FilmReply, PlaybackTicket};
use log::{info, warn};
use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::{runtime::Handle, sync::oneshot, task::AbortHandle, time::sleep};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(test)]
pub(crate) mod tests;

/// The name that the server's answers have for the only player here.
const PLAYER: &str = "mpv";

/// Sizes to ask for. The first is as much as the server ever sends.
const SIZES: [(u32, u32); 5] = [
    (8192, 4320),
    (3840, 2160),
    (1920, 1080),
    (1280, 720),
    (854, 480),
];

/// Which of them this computer still decodes in time, as far as is known. The
/// next film starts from there. It is forgotten with the process, because the
/// computer may only have been busy.
static LARGEST: AtomicUsize = AtomicUsize::new(0);

/// What the viewer has to do about a login that has run out.
const EXPIRED: &str =
    "Playback authorization expired. Sign in again, then retry playback.";

/// One film or episode, until the last source made for it is gone.
struct Film {
    api: Arc<dyn ApiService>,
    runtime: Handle,
    media: String,
    /// Of the original. Streams and subtitle files are parts of it.
    address: Url,
    playback: Mutex<FilmPlayback>,
    /// Where it was over before its time.
    ended_at: Mutex<Option<Duration>>,
}

/// A film the way the server last said to play it.
#[derive(Clone)]
pub(crate) struct OpenFilm {
    film: Arc<Film>,
    start: FilmStart,
    /// The subtitles that the server was asked for.
    asked: Option<FilmSubtitleChoice>,
}

/// Why playback may not go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Doubt {
    /// It ended well before its end.
    Short,
    /// mpv gave up on it.
    Failed,
    /// Nothing has arrived for a while.
    Waiting,
    /// Nothing has arrived for so long that nothing will.
    Stuck,
    /// mpv plays on without the picture or without the sound.
    Missing(FilmTrouble),
    /// The picture stays behind the sound, and this is its size.
    Slow(u32, u32),
    /// The viewer chose what only the server can draw, or take away.
    Subtitles,
}

/// What is to be done about it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Nothing is wrong with the film. It is over, or the wait goes on.
    Stands,
    Play(Box<PlaybackSource>),
    /// Nothing helps. The sentence is what the server says about it.
    GiveUp(Option<String>),
}

/// The way to a [`Verdict`]. It ends when this is dropped.
pub(crate) struct Settling {
    verdict: oneshot::Receiver<Verdict>,
    task: AbortHandle,
}

/// What the server's answer to a request comes to.
enum Asked {
    Play(OpenFilm),
    Unplayable(String),
    /// It did not come, or was of no use this time.
    Nothing,
    /// It will never be of any use.
    Refused,
}

/// Opens a film at `position`. Asking for the way to play it takes no longer
/// than getting access to it, except for a film new to the server.
pub(crate) async fn open(
    api: Arc<dyn ApiService>,
    server_url: &str,
    file: Uuid,
    position: Duration,
    languages: FilmLanguages,
) -> Result<PlaybackSource, String> {
    let media = file.to_string();
    let server = server_url.trim_end_matches('/');
    let address = Url::parse(&format!("{server}/api/v1/stream/{media}"));
    let (Ok(address), Ok(playback)) = (address, FilmPlayback::new(&media))
    else {
        warn!("Could not construct a valid protected playback URL");
        return Err("Could not prepare playback. Check the configured \
                    server URL."
            .into());
    };
    let film = Arc::new(Film {
        api,
        runtime: Handle::current(),
        media,
        address,
        playback: Mutex::new(playback),
        ended_at: Mutex::new(None),
    });
    let answer = async { Ok(film.ask(position, &languages).await) };
    let (ticket, answer) = tokio::try_join!(film.ticket(), answer)?;
    let open = match answer {
        Asked::Play(open) => open,
        Asked::Unplayable(message) => return Err(message),
        // The original is there without the server's advice.
        Asked::Nothing | Asked::Refused => OpenFilm {
            film,
            start: FilmStart::default(),
            asked: None,
        },
    };
    open.source(ticket)
}

/// What the viewer chose by hand, for the server's own choice of tracks.
pub(crate) fn languages(
    intent: Option<&TrackPreferenceIntent>,
) -> FilmLanguages {
    intent.map_or_else(FilmLanguages::default, |intent| FilmLanguages {
        audio_language: intent.audio_language.clone(),
        subtitle_language: intent.subtitle_language.clone(),
        subtitle_mode: Some(intent.subtitle_mode),
    })
}

impl OpenFilm {
    pub(crate) fn start(&self) -> &FilmStart {
        &self.start
    }

    /// Whether `other` is this film again, in whatever form.
    pub(crate) fn goes_on_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.film, &other.film)
    }

    /// The full address of a part of the film.
    pub(crate) fn address(&self, part: &str) -> Option<Url> {
        self.film.address.join(part).ok()
    }

    /// Takes note of the subtitles the viewer chose. True if that is a
    /// [`Doubt::Subtitles`], because the film has to come in another form.
    pub(crate) fn choose(&self, choice: Option<FilmSubtitleChoice>) -> bool {
        lock(&self.film.playback).choose_subtitle(choice)
    }

    /// The same with the soundtrack, by its number in the file. mpv has them
    /// all.
    pub(crate) fn choose_soundtrack(&self, number: Option<u32>) {
        lock(&self.film.playback).choose_soundtrack(number);
    }

    /// What the viewer chose, as far as the server has a name for it.
    pub(crate) fn chosen(&self) -> (Option<u32>, Option<FilmSubtitleChoice>) {
        let playback = lock(&self.film.playback);
        (playback.soundtrack(), playback.subtitle().cloned())
    }

    /// Whether the viewer chose other subtitles while this form of the film
    /// was on its way, and has to wait for the next one to see them.
    pub(crate) fn is_outdated(&self) -> bool {
        let (_, choice) = self.chosen();
        choice != self.asked && self.choose(choice)
    }

    /// Whether the server was asked for subtitles that are not to be had in
    /// this form of the film. mpv finds all of them in the original.
    pub(crate) fn lacks_subtitles(&self) -> bool {
        let Some(asked) = &self.asked else {
            return false;
        };
        let mut offered = self.start.subtitles.iter();
        self.start.stream.is_some()
            && *asked != FilmSubtitleChoice::Off
            && self.start.drawn.as_ref() != Some(asked)
            && !offered.any(|one| {
                one.choice == *asked && one.source != FilmSubtitleSource::Server
            })
    }

    /// Finds out what to do about `source`, which mpv plays at `position`,
    /// and wakes mpv's owner once that is known.
    pub(crate) fn settle(
        &self,
        source: PlaybackSource,
        doubt: Doubt,
        position: Duration,
        languages: FilmLanguages,
        wake: mpsc::SyncSender<()>,
    ) -> Settling {
        let (answer, verdict) = oneshot::channel();
        let film = Arc::clone(&self.film);
        let stream = self.start.stream.is_some();
        let task = self.film.runtime.spawn(async move {
            info!("Playback at {position:?} is in doubt: {doubt:?}");
            let verdict =
                film.settle(&source, stream, doubt, position, &languages);
            let _ = answer.send(verdict.await);
            let _ = wake.try_send(());
        });
        let task = task.abort_handle();
        Settling { verdict, task }
    }

    /// Wakes mpv's owner a little later, whatever mpv does until then.
    pub(crate) fn wake_later(
        &self,
        after: Duration,
        wake: mpsc::SyncSender<()>,
    ) -> AbortHandle {
        let later = self.film.runtime.spawn(async move {
            sleep(after).await;
            let _ = wake.try_send(());
        });
        later.abort_handle()
    }

    fn source(self, ticket: PlaybackTicket) -> Result<PlaybackSource, String> {
        let token = Zeroizing::new(ticket.access_token);
        if token.trim().is_empty()
            || token.bytes().any(|byte| byte.is_ascii_control())
        {
            warn!("Playback ticket endpoint returned an invalid access token");
            return Err("Could not authorize playback. Retry playback in a \
                        moment."
                .into());
        }
        let address = match &self.start.stream {
            Some(stream) => self.address(stream).ok_or_else(|| {
                "Could not prepare playback. Retry playback in a moment."
                    .to_string()
            })?,
            None => self.film.address.clone(),
        };
        // Keep the playback-scoped bearer token in the HTTP header, out of
        // URLs and logs.
        Ok(PlaybackSource::new(address)
            .with_playback_defaults(ticket.playback_defaults)
            .with_header("Authorization", format!("Bearer {}", token.as_str()))
            .with_film(self))
    }
}

impl PartialEq for OpenFilm {
    fn eq(&self, other: &Self) -> bool {
        self.goes_on_as(other) && self.start == other.start
    }
}

impl Eq for OpenFilm {}

impl Settling {
    pub(crate) fn verdict(&mut self) -> Option<Verdict> {
        match self.verdict.try_recv() {
            Ok(verdict) => Some(verdict),
            Err(oneshot::error::TryRecvError::Empty) => None,
            // Only when the runtime ends.
            Err(oneshot::error::TryRecvError::Closed) => {
                Some(Verdict::GiveUp(None))
            }
        }
    }
}

impl Drop for Settling {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Film {
    async fn ticket(&self) -> Result<PlaybackTicket, String> {
        let ticket = self.api.fetch_playback_ticket(&self.media).await;
        ticket.map_err(|error| {
            let error = error.to_string();
            warn!(
                "Failed to authorize playback stream: {}",
                redact_playback_url(&error)
            );
            ticket_failure_message(&error)
        })
    }

    async fn ask(
        self: &Arc<Self>,
        position: Duration,
        languages: &FilmLanguages,
    ) -> Asked {
        let size = LARGEST.load(Ordering::Relaxed);
        let answer = self.ask_as(report(SIZES[size]), position, languages);
        let answer = answer.await;
        if size > 0 && matches!(answer, Asked::Unplayable(_)) {
            // Nobody makes it smaller. Slow is better than not at all.
            let device = report(SIZES[0]);
            return self.ask_as(device, position, languages).await;
        }
        answer
    }

    async fn ask_as(
        self: &Arc<Self>,
        device: FilmDevice,
        position: Duration,
        languages: &FilmLanguages,
    ) -> Asked {
        let position = milliseconds(position);
        let (request, asked) = {
            let mut playback = lock(&self.playback);
            let asked = playback.subtitle().cloned();
            (playback.request(device, languages.clone(), position), asked)
        };
        let reply = match request {
            Ok(request) => self.api.send_film_request(request).await,
            Err(error) => {
                warn!("Could not ask how to play the film: {error}");
                None
            }
        };
        let mut playback = lock(&self.playback);
        let answer = match &reply {
            Some(reply) => playback.answered(
                reply.status,
                reply.retry_after.as_deref(),
                &reply.body,
            ),
            None => playback.unanswered(),
        };
        // An older server does not know the question.
        let refused = reply.is_some_and(|reply| {
            (400..500).contains(&reply.status)
                && !matches!(reply.status, 408 | 429)
        });
        match answer {
            FilmAnswer::Play { start } => Asked::Play(OpenFilm {
                film: Arc::clone(self),
                start,
                asked,
            }),
            FilmAnswer::Unplayable { message } => Asked::Unplayable(message),
            FilmAnswer::NoAnswer { .. } if refused => Asked::Refused,
            FilmAnswer::NoAnswer { .. } => Asked::Nothing,
        }
    }

    async fn settle(
        self: &Arc<Self>,
        source: &PlaybackSource,
        stream: bool,
        doubt: Doubt,
        position: Duration,
        languages: &FilmLanguages,
    ) -> Verdict {
        // Playback goes on meanwhile, and stays as it is if this fails.
        let mut optional = false;
        let mut trouble = match doubt {
            Doubt::Missing(part) => {
                optional = true;
                Some(part)
            }
            Doubt::Slow(width, height) => {
                if !decodes_less(width, height) {
                    return Verdict::Stands;
                }
                optional = true;
                None
            }
            Doubt::Subtitles => {
                optional = true;
                None
            }
            doubt => match (self.look(source).await, doubt) {
                (Some(trouble), _) => Some(trouble),
                (None, Doubt::Failed) => Some(FilmTrouble::Unknown),
                (None, Doubt::Waiting) => return Verdict::Stands,
                (None, Doubt::Short) if self.ends_at(position) => {
                    return Verdict::Stands;
                }
                (None, _) => Some(FilmTrouble::Network),
            },
        };
        // For the viewer, once nothing helps.
        let mut said = trouble.as_ref().and_then(complaint);
        loop {
            if let Some(trouble) = trouble {
                let recovery = lock(&self.playback).stopped(
                    PLAYER,
                    trouble,
                    milliseconds(position),
                );
                let FilmRecovery::Ask { after_seconds } = recovery else {
                    return Verdict::GiveUp(said);
                };
                sleep(Duration::from_secs(after_seconds)).await;
            }
            let (ticket, answer) =
                tokio::join!(self.ticket(), self.ask(position, languages));
            match (ticket, answer) {
                (_, Asked::Unplayable(message))
                | (Err(message), Asked::Refused) => {
                    return Verdict::GiveUp(Some(message));
                }
                (_, Asked::Refused) => return Verdict::GiveUp(said),
                (Ok(_), Asked::Play(open))
                    if optional && !stream && open.start.stream.is_none() =>
                {
                    return Verdict::Stands;
                }
                (Ok(ticket), Asked::Play(open)) => {
                    return match open.source(ticket) {
                        Ok(source) => Verdict::Play(Box::new(source)),
                        Err(message) => Verdict::GiveUp(Some(message)),
                    };
                }
                _ if optional => return Verdict::GiveUp(None),
                (ticket, _) => {
                    said = ticket.err().filter(|message| message == EXPIRED);
                    trouble = Some(FilmTrouble::Network);
                }
            }
        }
    }

    /// What the server has against giving out what mpv asked it for.
    async fn look(&self, source: &PlaybackSource) -> Option<FilmTrouble> {
        let headers = source.headers().iter().map(|header| {
            let value = header.value.expose_secret().to_owned();
            (header.name.clone(), value)
        });
        let address = source.uri().clone();
        let reply = self.api.look_at_film(address, headers.collect()).await;
        match reply {
            None => Some(FilmTrouble::Network),
            // The access has run out. The next answer comes with a new one.
            Some(FilmReply {
                status: 401 | 403,
                media_error: None,
                ..
            }) => Some(FilmTrouble::Network),
            Some(reply) if reply.status < 400 => None,
            Some(reply) => Some(FilmTrouble::Refused {
                status: reply.status,
                media_error: reply.media_error,
            }),
        }
    }

    /// Whether the film ended here before, and was opened again since. Its
    /// picture and sound can be shorter than it says it is.
    fn ends_at(&self, position: Duration) -> bool {
        let before = lock(&self.ended_at).replace(position);
        before.is_some_and(|before| {
            before.abs_diff(position) < Duration::from_secs(5)
        })
    }
}

impl Drop for Film {
    /// Tells the server, which can then end its work for this film at once.
    fn drop(&mut self) {
        let Some(request) = lock(&self.playback).closed() else {
            return;
        };
        let api = Arc::clone(&self.api);
        self.runtime.spawn(async move {
            api.send_film_request(request).await;
        });
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn milliseconds(position: Duration) -> u64 {
    u64::try_from(position.as_millis()).unwrap_or(u64::MAX)
}

/// Notes that pictures of this size are too much for this computer. False if
/// there is no smaller one to ask for, or the server was asked for it already.
fn decodes_less(width: u32, height: u32) -> bool {
    let pixels = |(width, height)| u64::from(width) * u64::from(height);
    let half = pixels((width, height)) / 2;
    let size = SIZES.iter().position(|size| pixels(*size) <= half);
    size.is_some_and(|size| LARGEST.fetch_max(size, Ordering::Relaxed) < size)
}

/// What mpv plays: everything. Whether this computer is fast enough for it
/// shows only once it plays, so the original always gets its chance.
fn report((max_width, max_height): (u32, u32)) -> FilmDevice {
    // Earlier servers know no word for all of them.
    let names = |known: &[&str]| {
        let all = known.iter().copied().chain(["*"]);
        all.map(str::to_owned).collect::<Vec<_>>()
    };
    let hdr = vec![
        FilmHdr::Hdr10,
        FilmHdr::Hdr10Plus,
        FilmHdr::Hlg,
        FilmHdr::DolbyVision,
    ];
    let video = names(&[
        "h264",
        "hevc",
        "av1",
        "vp9",
        "vp8",
        "mpeg2video",
        "mpeg4",
        "vc1",
        "wmv3",
    ]);
    let audio = names(&[
        "aac",
        "ac3",
        "eac3",
        "dts",
        "truehd",
        "flac",
        "opus",
        "vorbis",
        "mp3",
        "mp2",
        "alac",
        "pcm_s16le",
        "pcm_s24le",
        "wmav2",
    ]);
    let player = FilmPlayer {
        name: PLAYER.into(),
        containers: names(&[
            "matroska", "mp4", "mpegts", "m2ts", "mpeg", "avi", "asf", "flv",
            "ogg",
        ]),
        video: video
            .into_iter()
            .map(|codec| FilmVideoSupport {
                codec,
                profiles: Vec::new(),
                tags: Vec::new(),
                max_width,
                max_height,
                max_frame_rate: None,
                max_bit_rate: None,
                bit_depth: 12,
                chroma: vec![
                    FilmChroma::C420,
                    FilmChroma::C422,
                    FilmChroma::C444,
                    FilmChroma::Other,
                ],
                dolby_vision: vec![4, 5, 7, 8, 9, 10],
            })
            .collect(),
        audio: audio
            .into_iter()
            .map(|codec| FilmAudioSupport {
                codec,
                max_channels: 8,
                passthrough: false,
            })
            .collect(),
        subtitles: names(&[
            "subrip",
            "ass",
            "ssa",
            "mov_text",
            "webvtt",
            "hdmv_pgs_subtitle",
            "dvd_subtitle",
            "dvb_subtitle",
        ]),
        subtitle_files: vec![FilmSubtitleFormat::Ass, FilmSubtitleFormat::Srt],
        hdr: hdr.clone(),
        tone_maps: hdr,
        deinterlaces: true,
        stream: Some(FilmStreamSupport {
            video: ["hevc", "h264", "av1", "vp9"].map(str::to_owned).into(),
            audio: ["aac", "eac3", "ac3", "flac", "opus", "alac", "mp3"]
                .map(str::to_owned)
                .into(),
            audio_tracks: true,
            // They come as files, which mpv loads whole.
            subtitles: false,
            adaptive: false,
        }),
    };
    FilmDevice {
        players: vec![player],
        screen: FilmScreen {
            width: 3840,
            height: 2160,
        },
        audio_channels: 8,
    }
}

/// What the server says against giving the film out, for the viewer. It has
/// more to say than that about a film it cannot play in any form.
fn complaint(trouble: &FilmTrouble) -> Option<String> {
    let FilmTrouble::Refused { media_error, .. } = trouble else {
        return None;
    };
    let sentence = match media_error.as_deref() {
        Some("library-offline") => {
            "The media library appears to be offline. Retry once its storage \
             is back."
        }
        Some("file-missing" | "media-not-found" | "media-unavailable") => {
            "The media file is missing on the server. Retry once it is back."
        }
        Some("file-inaccessible") => {
            "The server cannot access this media file. Check the library \
             storage and retry."
        }
        Some("conversion-failed") => {
            "The server could not convert this video. Retry playback."
        }
        Some("playback-ended" | "conversion-changed") => {
            "The server ended this stream. Retry playback."
        }
        _ => "The server could not send this video. Retry playback.",
    };
    Some(sentence.into())
}

fn ticket_failure_message(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("unauthorized")
        || lower.contains("please login")
        || lower.contains("login again")
        || lower.contains("token refresh")
    {
        EXPIRED.to_string()
    } else {
        "Could not authorize playback. Check your connection and retry."
            .to_string()
    }
}
