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
    FilmAdvice, FilmAnswer, FilmAudioSupport, FilmChroma, FilmDetail,
    FilmDevice, FilmHdr, FilmLanguages, FilmLoading, FilmPlayback, FilmPlayer,
    FilmQuality, FilmRecovery, FilmScale, FilmScreen, FilmSource, FilmStart,
    FilmStreamSupport, FilmSubtitleChoice, FilmSubtitleFormat,
    FilmSubtitleSource, FilmTrouble, FilmVideoSupport,
};
use ferrex_player_api::services::api::{ApiService, FilmReply, PlaybackTicket};
use ferrex_player_foundation::repository::RepositoryError;
use log::{info, warn};
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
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

/// So long does playback wait for a server that is away. One that restarts is
/// back within a minute or so.
pub const PATIENCE: Duration = Duration::from_secs(120);

/// What the viewer has to do about a login that has run out.
const EXPIRED: &str =
    "Playback authorization expired. Sign in again, then retry playback.";

/// The film opened last from each server. What it showed about the connection
/// holds for the next one.
static LAST: LazyLock<Mutex<HashMap<String, Known>>> =
    LazyLock::new(Mutex::default);

/// What is known, and when the milliseconds began that it counts in.
type Known = (Instant, Arc<Mutex<FilmPlayback>>);

/// One film or episode, until the last source made for it is gone.
struct Film {
    api: Arc<dyn ApiService>,
    runtime: Handle,
    media: String,
    /// Of the original. Streams and subtitle files are parts of it.
    address: Url,
    since: Instant,
    playback: Arc<Mutex<FilmPlayback>>,
    /// Where it was over before its time.
    ended_at: Mutex<Option<Duration>>,
    /// The number in the file of the soundtrack that plays.
    heard: Mutex<Option<u32>>,
    /// What came with the refusal that ended it.
    offer: Mutex<Option<Offer>>,
    /// Others watch along, or can.
    together: AtomicBool,
    /// The most bits that have come in a second.
    fastest: AtomicU64,
}

/// A film the way the server last said to play it.
#[derive(Clone)]
pub(crate) struct OpenFilm {
    film: Arc<Film>,
    /// The file that plays, which can be another one than was asked for.
    file: String,
    start: FilmStart,
    asked: Wanted,
}

/// Why a film does not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// A sentence for the viewer.
    pub message: String,
    pub offer: Option<Offer>,
}

/// Another source that would play the title if the viewer agreed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub(crate) file: String,
    pub(crate) name: String,
}

/// What the viewer had chosen when the server was asked.
#[derive(Clone, Default)]
struct Wanted {
    subtitles: Option<FilmSubtitleChoice>,
    quality: FilmQuality,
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
    /// The viewer chose how much of the film to get.
    Quality,
    /// The viewer picked this file to play the title from.
    Source(String),
    /// Others watch along from now on, and they see another cut.
    Together,
    /// The connection is too slow for it.
    Connection,
    /// What the connection carries now is unknown. So many bytes of the
    /// original, read for no longer than this, show it.
    Unmeasured { bytes: u64, within: Duration },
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

/// The server gave no access to a file.
struct NoTicket {
    /// For the viewer.
    message: String,
    /// It did not decide about it. Asking again can help.
    passes: bool,
}

/// What came back from the server, and what the viewer had chosen by then.
struct Reply {
    reply: Option<FilmReply>,
    asked: Wanted,
}

/// What the server's answer to a request comes to.
enum Asked {
    Play {
        open: OpenFilm,
        /// That is what plays already.
        same: bool,
    },
    Unplayable(String),
    /// It did not come, or was of no use this time.
    Nothing,
    /// It will never be of any use.
    Refused,
}

/// Opens a film at `position`, from the source that the viewer has just picked,
/// if any. Where others watch `together` with them it is the title's own cut.
/// Asking for the way to play it takes no longer than getting access to it,
/// except for a film new to the server.
pub(crate) async fn open(
    api: Arc<dyn ApiService>,
    server_url: &str,
    file: Uuid,
    position: Duration,
    languages: FilmLanguages,
    pick: Option<&str>,
    together: bool,
) -> Result<PlaybackSource, Refusal> {
    let media = file.to_string();
    let server = server_url.trim_end_matches('/');
    let address = Url::parse(&format!("{server}/api/v1/stream/{media}"));
    let (Ok(address), Some((since, playback))) =
        (address, follow(server, &media))
    else {
        warn!("Could not construct a valid protected playback URL");
        return Err(Refusal::from(
            "Could not prepare playback. Check the configured server URL.",
        ));
    };
    lock(&playback).watch_together(together);
    if let Some(file) = pick {
        // Only what names no file is an error, and this came from the server.
        let _ = lock(&playback).pick(file);
    }
    let film = Arc::new(Film {
        api,
        runtime: Handle::current(),
        media,
        address,
        since,
        playback,
        ended_at: Mutex::new(None),
        heard: Mutex::new(None),
        offer: Mutex::new(None),
        together: AtomicBool::new(together),
        fastest: AtomicU64::new(0),
    });
    let (ticket, reply) = film.admitted(position, &languages).await?;
    let open = match film.read(reply, true) {
        Asked::Play { open, .. } => open,
        Asked::Unplayable(message) => {
            let offer = Offer::of(&lock(&film.playback));
            return Err(Refusal { message, offer });
        }
        // The original is there without the server's advice.
        Asked::Nothing | Asked::Refused => OpenFilm {
            file: film.media.clone(),
            film,
            start: FilmStart::default(),
            asked: Wanted::default(),
        },
    };
    Ok(open.source(ticket)?)
}

/// A film that is opened after the last one from the same server.
fn follow(server: &str, media: &str) -> Option<Known> {
    let now = Instant::now();
    let mut last = lock(&LAST);
    let (since, playback) = match last.get(server) {
        Some((since, before)) => {
            let time = milliseconds(now.saturating_duration_since(*since));
            (*since, lock(before).next(time, media))
        }
        None => (now, FilmPlayback::new(media)),
    };
    let known = (since, Arc::new(Mutex::new(playback.ok()?)));
    last.insert(server.to_owned(), known.clone());
    Some(known)
}

/// What the viewer chose by hand, for the server's own choice of tracks.
pub(crate) fn languages(
    intent: Option<&TrackPreferenceIntent>,
) -> FilmLanguages {
    let mut languages =
        intent.map_or_else(FilmLanguages::default, |intent| FilmLanguages {
            audio_language: intent.audio_language.clone(),
            subtitle_language: intent.subtitle_language.clone(),
            subtitle_mode: Some(intent.subtitle_mode),
            ..FilmLanguages::default()
        });
    languages.prefer_audio_description =
        crate::audio_output::prefers_audio_description();
    languages
}

impl<T: Into<String>> From<T> for Refusal {
    fn from(message: T) -> Self {
        Self {
            message: message.into(),
            offer: None,
        }
    }
}

impl Offer {
    fn of(playback: &FilmPlayback) -> Option<Self> {
        let file = playback.offered()?;
        let mut sources = playback.sources().iter();
        let name = sources.find(|one| one.file == file)?.name.clone();
        Some(Self { file, name })
    }

    /// What it does, for a button.
    pub fn label(&self) -> String {
        match self.name.as_str() {
            "This server" => "Play from this server".into(),
            name => format!("Play from {name}"),
        }
    }
}

impl OpenFilm {
    pub(crate) fn start(&self) -> &FilmStart {
        &self.start
    }

    /// Follow replans in the same film. An unsupported delivery hides cues.
    pub(crate) fn original_session(&self) -> Option<Uuid> {
        lock(&self.film.playback).original_session()
    }

    /// Whether `other` is this film again, in whatever form.
    pub(crate) fn goes_on_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.film, &other.film)
    }

    /// Whether that comes from the same file. Another one counts its tracks
    /// anew.
    pub(crate) fn has_file_of(&self, other: &Self) -> bool {
        self.goes_on_as(other) && self.file == other.file
    }

    /// Whether the server last spoke of the same file.
    pub(crate) fn is_current(&self) -> bool {
        self.file == lock(&self.film.playback).file()
    }

    /// Whether what is known about the times in the file that was asked for
    /// holds for what plays.
    pub(crate) fn plays_own_file(&self) -> bool {
        lock(&self.film.playback).plays_own_file()
    }

    /// Everything that can play the title, unless that is one file.
    pub(crate) fn sources(&self) -> Vec<FilmSource> {
        lock(&self.film.playback).sources().to_vec()
    }

    /// Whether this is the file that plays.
    pub(crate) fn plays(&self, file: &str) -> bool {
        self.file == file
    }

    /// Takes note of the source that the viewer picked. True if that is a
    /// [`Doubt::Source`].
    pub(crate) fn pick(&self, file: &str) -> bool {
        lock(&self.film.playback).pick(file).is_ok()
    }

    /// Takes note of whether others watch along. True if that is a
    /// [`Doubt::Together`].
    pub(crate) fn watch_together(&self, together: bool) -> bool {
        let before = self.film.together.swap(together, Ordering::Relaxed);
        before != together && lock(&self.film.playback).watch_together(together)
    }

    /// What would play in its place, once it does not play any more.
    pub(crate) fn offer(&self) -> Option<Offer> {
        lock(&self.film.offer).clone()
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

    /// Takes note of how much of the film the viewer wants. True if that is a
    /// [`Doubt::Quality`].
    pub(crate) fn choose_quality(&self, quality: FilmQuality) -> bool {
        lock(&self.film.playback).choose_quality(quality)
    }

    /// What the viewer chose while this form of the film was on its way, if
    /// they have to wait for the next one to get it.
    pub(crate) fn outdated(&self) -> Option<Doubt> {
        let (_, subtitles) = self.chosen();
        if subtitles != self.asked.subtitles && self.choose(subtitles) {
            return Some(Doubt::Subtitles);
        }
        let quality = lock(&self.film.playback).quality();
        (quality != self.asked.quality).then_some(Doubt::Quality)
    }

    /// A few words about how the film plays, unless it is the original.
    pub(crate) fn note(&self) -> Option<String> {
        lock(&self.film.playback).note()
    }

    /// The qualities that the viewer can choose from.
    pub(crate) fn scale(&self) -> Option<FilmScale> {
        let fastest = self.film.fastest.load(Ordering::Relaxed);
        let speed = Some(fastest).filter(|speed| *speed > 0);
        lock(&self.film.playback).scale(None, speed)
    }

    /// All there is to know about what plays.
    pub(crate) fn details(&self) -> Vec<FilmDetail> {
        let heard = *lock(&self.film.heard);
        lock(&self.film.playback).details(heard)
    }

    /// The soundtrack that plays, by its number in the file.
    pub(crate) fn hears(&self, number: Option<u32>) {
        *lock(&self.film.heard) = number;
    }

    /// So many bits have come in a second. A stream comes no faster than the
    /// server makes it, which says little about the connection.
    pub(crate) fn carries(&self, bits: u64) {
        if self.start.stream.is_none() {
            self.film.fastest.fetch_max(bits, Ordering::Relaxed);
        }
    }

    /// Whether the server was asked for subtitles that are not to be had in
    /// this form of the film. mpv finds all of them in the original.
    pub(crate) fn lacks_subtitles(&self) -> bool {
        let Some(asked) = &self.asked.subtitles else {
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

    /// mpv got on by itself while it was still in doubt.
    pub(crate) fn went_on(&self) {
        lock(&self.film.playback).went_on();
    }

    /// How the film loads, about once a second while it should play. What is
    /// to be found out about the connection, if anything.
    pub(crate) fn loads(
        &self,
        now: Instant,
        loading: FilmLoading,
    ) -> Option<Doubt> {
        let time = self.film.clock(now);
        match lock(&self.film.playback).loading(time, loading) {
            FilmAdvice::GoOn => None,
            FilmAdvice::Ask => Some(Doubt::Connection),
            FilmAdvice::Measure { bytes, within_ms } => {
                let within = Duration::from_millis(within_ms);
                Some(Doubt::Unmeasured { bytes, within })
            }
        }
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
        let open = self.clone();
        let task = self.film.runtime.spawn(async move {
            info!("Playback at {position:?} is in doubt: {doubt:?}");
            let film = &open.film;
            let verdict =
                film.settle(&source, &open, doubt, position, &languages);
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
        let address = match &self.start.stream {
            Some(stream) => self.address(stream).ok_or_else(|| {
                "Could not prepare playback. Retry playback in a moment."
                    .to_string()
            })?,
            None => self.film.address.clone(),
        };
        Ok(authorized(address, ticket)?.with_film(self))
    }
}

/// A ticket is scoped to a single file. The bearer never travels in a URL,
/// including inside an EDL used for a short replay.
pub(crate) fn authorized(
    address: Url,
    ticket: PlaybackTicket,
) -> Result<PlaybackSource, String> {
    let token = Zeroizing::new(ticket.access_token);
    if token.trim().is_empty()
        || token.bytes().any(|byte| byte.is_ascii_control())
    {
        warn!("Playback ticket endpoint returned an invalid access token");
        return Err(
            "Could not authorize playback. Retry playback in a moment.".into(),
        );
    }
    Ok(PlaybackSource::new(address)
        .with_playback_defaults(ticket.playback_defaults)
        .with_dialogue(
            ticket
                .episode_sequence
                .as_ref()
                .and_then(|s| s.dialogue.clone()),
        )
        .with_episode_sequence(ticket.episode_sequence)
        .with_header("Authorization", format!("Bearer {}", token.as_str())))
}

impl PartialEq for OpenFilm {
    fn eq(&self, other: &Self) -> bool {
        self.has_file_of(other) && self.start == other.start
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
    /// The same moment for [`FilmPlayback`].
    fn clock(&self, at: Instant) -> u64 {
        milliseconds(at.saturating_duration_since(self.since))
    }

    /// Access to the film, and how to play it. A server that is away for a
    /// moment gets asked for both again.
    async fn admitted(
        &self,
        position: Duration,
        languages: &FilmLanguages,
    ) -> Result<(PlaybackTicket, Reply), String> {
        let end = tokio::time::Instant::now() + PATIENCE;
        let mut pause = 1;
        loop {
            let reply = async { Ok(self.ask(position, languages).await) };
            match tokio::try_join!(self.ticket(), reply) {
                Ok(answers) => return Ok(answers),
                Err(NoTicket { passes: true, .. })
                    if tokio::time::Instant::now() < end => {}
                Err(refused) => return Err(refused.message),
            }
            sleep(Duration::from_secs(pause)).await;
            pause = (pause * 2).min(5);
        }
    }

    async fn ticket(&self) -> Result<PlaybackTicket, NoTicket> {
        let ticket = self.api.fetch_playback_ticket(&self.media).await;
        ticket.map_err(|error| {
            warn!(
                "Failed to authorize playback stream: {}",
                redact_playback_url(&error.to_string())
            );
            NoTicket {
                message: ticket_failure_message(&error),
                passes: passes(&error),
            }
        })
    }

    async fn ask(
        &self,
        position: Duration,
        languages: &FilmLanguages,
    ) -> Reply {
        let size = LARGEST.load(Ordering::Relaxed);
        let reply = self.ask_as(report(SIZES[size]), position, languages);
        let reply = reply.await;
        let refused = reply
            .reply
            .as_ref()
            .is_some_and(|reply| reply.status == 422);
        if size > 0 && refused {
            // Nobody makes it smaller. Slow is better than not at all.
            let device = report(SIZES[0]);
            return self.ask_as(device, position, languages).await;
        }
        reply
    }

    async fn ask_as(
        &self,
        device: FilmDevice,
        position: Duration,
        languages: &FilmLanguages,
    ) -> Reply {
        let position = milliseconds(position);
        let (request, asked) = {
            let mut playback = lock(&self.playback);
            let asked = Wanted {
                subtitles: playback.subtitle().cloned(),
                quality: playback.quality(),
            };
            (playback.request(device, languages.clone(), position), asked)
        };
        let reply = match request {
            Ok(request) => self.api.send_film_request(request).await,
            Err(error) => {
                warn!("Could not ask how to play the film: {error}");
                None
            }
        };
        Reply { reply, asked }
    }

    /// What the server has said. If mpv is not `admitted` to what it is to
    /// play now, it goes on with what it has, as if nothing had come.
    fn read(self: &Arc<Self>, reply: Reply, admitted: bool) -> Asked {
        let Reply { reply, asked } = reply;
        let reply = reply.filter(|reply| admitted || reply.status >= 400);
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
            FilmAnswer::Play { start, same } => Asked::Play {
                open: OpenFilm {
                    film: Arc::clone(self),
                    file: playback.file(),
                    start,
                    asked,
                },
                same,
            },
            FilmAnswer::Unplayable { message, .. } => {
                Asked::Unplayable(message)
            }
            FilmAnswer::NoAnswer { .. } if refused => Asked::Refused,
            FilmAnswer::NoAnswer { .. } => Asked::Nothing,
        }
    }

    /// `playing` is the form of it that mpv has.
    async fn settle(
        self: &Arc<Self>,
        source: &PlaybackSource,
        playing: &OpenFilm,
        doubt: Doubt,
        position: Duration,
        languages: &FilmLanguages,
    ) -> Verdict {
        let picked = match &doubt {
            Doubt::Source(file) => Some(file.clone()),
            _ => None,
        };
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
            Doubt::Subtitles
            | Doubt::Quality
            | Doubt::Source(_)
            | Doubt::Together
            | Doubt::Connection => {
                optional = true;
                None
            }
            Doubt::Unmeasured { bytes, within } => {
                let (original, headers) =
                    (self.address.clone(), headers(source));
                let measured =
                    self.api.measure_film(original, headers, bytes, within);
                let (bytes, took) = measured.await.unwrap_or_default();
                info!("The connection carried {bytes} bytes in {took} ms");
                let now = self.clock(Instant::now());
                if !lock(&self.playback).measured(now, bytes, took) {
                    return Verdict::Stands;
                }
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
        let ends = trouble.is_some();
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
            let (ticket, reply) =
                tokio::join!(self.ticket(), self.ask(position, languages));
            let answer = self.read(reply, ticket.is_ok());
            match (ticket, answer) {
                (_, Asked::Unplayable(message)) => {
                    if ends {
                        let offer = Offer::of(&lock(&self.playback));
                        *lock(&self.offer) = offer;
                    }
                    return Verdict::GiveUp(Some(message));
                }
                (Err(refused), Asked::Refused) => {
                    return Verdict::GiveUp(Some(refused.message));
                }
                (_, Asked::Refused) => return Verdict::GiveUp(said),
                (Ok(_), Asked::Play { open, same })
                    if optional
                        && open.file == playing.file
                        && (same
                            || playing.start.stream.is_none()
                                && open.start.stream.is_none()) =>
                {
                    // Nothing comes from the source that the viewer picked.
                    let missed = picked.is_some_and(|file| file != open.file);
                    return if missed {
                        Verdict::GiveUp(None)
                    } else {
                        Verdict::Stands
                    };
                }
                (Ok(ticket), Asked::Play { mut open, .. }) => {
                    if open.file != playing.file {
                        // They were chosen among those of the other file.
                        open.asked.subtitles = None;
                    }
                    return match open.source(ticket) {
                        Ok(source) => Verdict::Play(Box::new(source)),
                        Err(message) => Verdict::GiveUp(Some(message)),
                    };
                }
                _ if optional => return Verdict::GiveUp(None),
                (ticket, _) => {
                    let refused = ticket.err().map(|refused| refused.message);
                    said = refused.filter(|message| message == EXPIRED);
                    trouble = Some(FilmTrouble::Network);
                }
            }
        }
    }

    /// What the server has against giving out what mpv asked it for.
    async fn look(&self, source: &PlaybackSource) -> Option<FilmTrouble> {
        let address = source.uri().clone();
        let reply = self.api.look_at_film(address, headers(source)).await;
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

/// What mpv sends along with every request for the film.
fn headers(source: &PlaybackSource) -> Vec<(String, String)> {
    let headers = source.headers().iter().map(|header| {
        let value = header.value.expose_secret().to_owned();
        (header.name.clone(), value)
    });
    headers.collect()
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn milliseconds(position: Duration) -> u64 {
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

#[cfg(ferrex_webos)]
mod webos;
#[cfg(ferrex_webos)]
use webos::report;

#[cfg(not(ferrex_webos))]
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
                frame_rate_limit: None,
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

/// The server is away or starting, or cannot answer just now.
fn passes(error: &RepositoryError) -> bool {
    match error {
        RepositoryError::Unanswered(_) => true,
        RepositoryError::HttpStatus { status, .. } => {
            matches!(status, 408 | 425 | 429 | 500 | 502..=599)
        }
        _ => false,
    }
}

fn ticket_failure_message(error: &RepositoryError) -> String {
    let lower = error.to_string().to_ascii_lowercase();
    if matches!(error, RepositoryError::HttpStatus { status: 401, .. })
        || lower.contains("unauthorized")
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
