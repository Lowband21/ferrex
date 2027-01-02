//! Films being played: what each viewer was given, and the converted streams
//! behind it.

use super::{
    coverage::coverage,
    documents::Documents,
    inspector::{Inspector, InspectorError},
};
use crate::infra::origins::{self, GetError, Holder, Origins, window::Film};
use chrono::{DateTime, Duration as Interval, Utc};
use ferrex_core::{
    api::types::playback::{
        ConversionLimits, PlaybackActivity, PlaybackCoverage, Watching,
        WatchingKey,
    },
    database::repositories::{
        media_inspections::Facts,
        origins::taken::{self, RemoteFile},
        playbacks::{
            KnownDevice, NewPlayback, Playbacks as Store, StoredStream, Viewer,
            Watched,
        },
        viewings::{Seen, Viewings},
    },
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
    types::LibraryId,
};
use ferrex_model::playback::{
    defaults::PlaybackDefaults,
    device::SubtitleFormat,
    facts::MediaFacts,
    plan::{
        Detail, Method, Playback, PlaybackRequest, Quality, Reason,
        SubtitleChoice,
    },
};
use ferrex_sources::SourceError;
use ferrex_transcode::{
    answer::{Addresses, answer, summary},
    engine::{Asset, Saved, Session, Source, TrackError},
    hardware::{Now, Routes},
    input::Input,
    inspect::InspectError,
    plan::{Plan, Situation, plan_or_try},
    subtitles::{self, Beside},
};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use url::form_urlencoded::byte_serialize;
use uuid::Uuid;

/// A paused player keeps what it has loaded and asks for nothing. Its
/// converter stops after this long, and starts again where it is needed.
const STOP_AFTER: Duration = Duration::from_secs(75);
/// After this long nothing of a stream stays in memory.
const FORGET_AFTER: Duration = Duration::from_secs(600);
/// A viewer can come back to a paused film for this long.
const KEEP_FOR: Interval = Interval::hours(24);
/// Streams one account can have open. The one used longest ago makes room.
const STREAMS_PER_USER: usize = 8;
/// A player that loaded nothing for so long has not only filled its buffer.
const AWAY_AFTER: Duration = Duration::from_secs(120);
/// The same, once its device plays something else.
const LEFT_AFTER: Duration = Duration::from_secs(10);
/// Answers about which file plays that stay in memory. The database has them
/// all.
const REMEMBERED: usize = 10_000;
/// How long a film stays stopped. Apps ask again by themselves for a while,
/// and whoever presses play later means it.
const STOPPED_FOR: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Playbacks {
    pub(crate) stories: super::story::Reels,
    cue_reports: Mutex<super::markers::ReportWindow>,
    pub(crate) marker_worker: super::markers::Monitor,
    inspector: Arc<Inspector>,
    /// Who has the films that are not here.
    origins: Origins,
    store: Store,
    viewings: Viewings,
    records: AtomicBool,
    /// When it was written down last what everybody watches.
    written: Mutex<Option<Instant>>,
    routes: Routes,
    /// The file with what was found out about this machine's hardware.
    survey: PathBuf,
    /// Someone wants to know it anew.
    retest: watch::Sender<bool>,
    documents: Documents,
    /// Whoever holds it decides how one film is played, or by which limits.
    deciding: tokio::sync::Mutex<()>,
    live: Mutex<HashMap<Uuid, Arc<Live>>>,
    originals: Mutex<HashMap<Viewer, Load>>,
    /// The file that plays in the place of the one that somebody's app asks
    /// for, or `None` if that one does. The database knows all of them.
    standing_in: Mutex<HashMap<Viewer, Option<Uuid>>>,
    /// Whose film an administrator stopped, and when.
    stopped: Mutex<HashMap<Viewer, Instant>>,
    /// A player asks for picture and sound at once. The first of them brings
    /// a stream back after a restart, and the other waits for it.
    restoring: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    /// Films whose conversion broke, by their file.
    broken: Mutex<BTreeMap<Uuid, Broken>>,
}

/// A film that stopped because it could not be converted.
#[derive(Debug, Clone)]
pub struct Broken {
    playback: Uuid,
    at: DateTime<Utc>,
    pub file: Uuid,
    pub library: LibraryId,
    pub title: String,
    /// Who watched it.
    pub user: String,
    /// What the converter said.
    pub why: String,
}

/// A converted stream with someone watching.
#[derive(Debug)]
struct Live {
    viewer: Viewer,
    /// The file that it is made from.
    plays: Uuid,
    session: Session,
    /// Whether the film is one that an origin has.
    is_remote: bool,
    /// Where it was opened, until its player asks for a part of it.
    unplayed: Mutex<Option<Uuid>>,
    used: Mutex<Instant>,
    /// As it is in the database.
    saved: Mutex<Saved>,
}

impl Live {
    fn idle(&self) -> Duration {
        lock(&self.used).elapsed()
    }
}

/// How an original is being loaded.
#[derive(Debug)]
struct Load {
    /// Responses its player still reads.
    open: usize,
    /// When it last stopped to read one.
    used: Instant,
    /// Its app has said that the viewer left.
    over: bool,
    /// Ends the responses its player still reads.
    stop: CancellationToken,
}

impl Load {
    fn goes_on(&self) -> bool {
        !self.over && (self.open > 0 || self.used.elapsed() < AWAY_AFTER)
    }
}

/// A response with an original that its player still reads.
#[derive(Debug)]
pub struct Loading {
    playbacks: Arc<Playbacks>,
    viewer: Viewer,
    stop: CancellationToken,
}

impl Loading {
    /// Is cancelled when an administrator stops the film.
    pub fn stop(&self) -> CancellationToken {
        self.stop.clone()
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        let mut originals = lock(&self.playbacks.originals);
        if let Some(load) = originals.get_mut(&self.viewer) {
            load.open -= 1;
            load.used = Instant::now();
        }
    }
}

/// Who wants to watch, and what.
#[derive(Debug, Clone)]
pub struct Viewing {
    pub user: Uuid,
    pub device: Option<Uuid>,
    /// The file that the app asks for. It names what it plays by this.
    pub media: Uuid,
    /// The file that plays, which can be another one of the same title.
    pub plays: Uuid,
    pub path: PathBuf,
    /// The file as an origin has it, if it is not on this server.
    pub from: Option<RemoteFile>,
    /// What they usually hear and read.
    pub defaults: PlaybackDefaults,
}

impl Viewing {
    fn viewer(&self) -> Viewer {
        Viewer {
            user_id: self.user,
            device_session_id: self.device,
            media_file_id: self.media,
        }
    }

    /// Tells where the film comes from, beside its picture and its sound.
    fn says(&self) -> Option<Detail> {
        Some(Detail {
            label: "Source".into(),
            value: self.from.as_ref()?.origin_name.clone(),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("nothing can play this file on this device")]
    Unplayable(Vec<Reason>),
    #[error("the request names no player")]
    NoPlayer,
    #[error("the file is not there: {0}")]
    Unavailable(std::io::Error),
    /// The one who has the film does not send it.
    #[error(transparent)]
    Source(#[from] GetError),
    #[error("too many files are being inspected")]
    Busy,
    #[error("an administrator stopped this film")]
    Stopped,
    #[error(transparent)]
    Store(#[from] MediaError),
}

#[derive(Debug, thiserror::Error)]
pub enum AssetError {
    /// The app has to ask for the film again.
    #[error("this playback has ended")]
    Ended,
    #[error("no such part")]
    NotFound,
    #[error(transparent)]
    Failed(TrackError),
    #[error(transparent)]
    Store(#[from] MediaError),
}

impl Playbacks {
    pub fn new(
        inspector: Arc<Inspector>,
        routes: Routes,
        survey: PathBuf,
        pool: PgPool,
        origins: Origins,
    ) -> Self {
        Self {
            stories: Default::default(),
            cue_reports: Mutex::default(),
            marker_worker: Default::default(),
            inspector,
            origins,
            store: Store::new(pool.clone()),
            viewings: Viewings::new(pool),
            records: AtomicBool::new(true),
            written: Mutex::default(),
            routes,
            survey,
            retest: watch::Sender::new(false),
            documents: Documents::new(),
            deciding: tokio::sync::Mutex::default(),
            live: Mutex::default(),
            originals: Mutex::default(),
            standing_in: Mutex::default(),
            stopped: Mutex::default(),
            restoring: Mutex::default(),
            broken: Mutex::default(),
        }
    }

    /// Decides how a film is played, and gets it going.
    pub async fn open(
        &self,
        viewing: &Viewing,
        request: &PlaybackRequest,
    ) -> Result<Playback, OpenError> {
        let id = Uuid::now_v7();
        if request.device.players.is_empty() {
            return Err(OpenError::NoPlayer);
        }
        if self.is_stopped(&viewing.viewer()) {
            return Err(OpenError::Stopped);
        }
        let found = self.find(viewing).await;
        let (film, remote) = match found {
            // Some origins send a film only from its start, or do not say how
            // long it is. A player may make do with that.
            Err(GetError::Source(SourceError::CannotSeek)) => {
                return self.open_as_it_is(id, viewing, request).await;
            }
            found => found?,
        };
        let looked = self.inspector.facts(viewing.plays, &film).await;
        let known = match looked {
            Ok(known) => known,
            Err(InspectorError::Busy) => return Err(OpenError::Busy),
            Err(InspectorError::Store(error)) => return Err(error.into()),
            Err(InspectorError::Inspect(InspectError::Unavailable(error))) => {
                return Err(OpenError::Unavailable(error));
            }
            Err(
                error @ (InspectorError::Inspect(_)
                | InspectorError::KnownFailure(_)),
            ) => {
                let trouble = remote.as_ref().and_then(Film::trouble);
                let trouble = trouble
                    .filter(|one| !matches!(one, SourceError::CannotSeek));
                if let Some(trouble) = trouble {
                    // That says nothing about the film.
                    return Err(GetError::from(trouble).into());
                }
                tracing::info!(media = %viewing.media, %error,
                    "playing a file that could not be inspected");
                return self.open_as_it_is(id, viewing, request).await;
            }
        };
        let files = match remote {
            Some(_) => Vec::new(),
            None => beside(&viewing.path).await,
        };
        let without = remote.as_ref().map(|_| without_files(request));
        let situation = Situation {
            facts: &known.facts,
            keyframes: known.keyframes.as_ref(),
            files: &files,
            defaults: &viewing.defaults,
            request: without.as_ref().unwrap_or(request),
        };
        let answered = |id, plan: &Plan, now: &Now| {
            let mut playback = answer(id, &situation, plan, now, &Relative(id));
            playback.details.extend(viewing.says());
            playback
        };
        let old = self.replaced(viewing, request).await?;
        self.end_unplayed(viewing, request.replaces).await?;
        self.rest_what_was_left(viewing, request.replaces);
        // One after the other. Two at once would both take the last place.
        let turn = self.deciding.lock().await;
        let number = old.as_ref().map(|(_, old)| old.session.number());
        let mut now = self.routes.now_without(number, &viewing.path).await;
        let same = |one: &Live| {
            one.viewer.media_file_id == viewing.media
                && one.plays == viewing.plays
        };
        if old.as_ref().is_some_and(|(_, old)| same(old)) {
            now = now.going_on();
        }
        let plan = plan_or_try(&situation, &now)
            .map_err(|refused| OpenError::Unplayable(refused.reasons))?;
        if let (Some(stream), Some((id, old))) = (&plan.stream, &old)
            && request.still_playing
            && same(old)
            && old.session.is(stream)
        {
            return Ok(answered(*id, &plan, &now));
        }
        if let Some((_, old)) = old {
            // It makes room, and goes on if it is not replaced after all.
            old.session.rest(Duration::ZERO, FORGET_AFTER);
        }
        let saved = match &plan.stream {
            Some(stream) => {
                let start = request.position.unwrap_or(0.0).max(0.0) * 1000.0;
                let session = Session::new(
                    source(film, &known, files.clone()),
                    stream.clone(),
                    &now,
                );
                let session =
                    session.map_err(|_| OpenError::Unplayable(vec![]))?;
                session.prepare(start as u64);
                Some(self.start(id, viewing, session))
            }
            None => None,
        };
        drop(turn);
        let added = async {
            // Its viewer has to hear now that nothing comes, not from a
            // player that waits for the first picture.
            if let Some(film) = &remote {
                let comes = match saved {
                    Some(_) => film.ready().await,
                    None => film.expects().await,
                };
                comes.map_err(GetError::from)?;
            }
            self.add(id, viewing, request, Some(&plan), saved.as_ref())
                .await
                .map_err(OpenError::from)
        };
        if let Err(error) = added.await {
            // Nobody would ever ask for it.
            lock(&self.live).remove(&id);
            return Err(error);
        }
        self.replace(viewing, request).await;
        tracing::info!(playback = %id, media = %viewing.media,
            plays = %viewing.plays, player = %plan.player, method = ?plan.method,
            reasons = ?plan.reasons, "playback opened");
        Ok(answered(id, &plan, &now))
    }

    /// Has a player try a file that nobody here can look into. It may
    /// understand what FFprobe does not.
    async fn open_as_it_is(
        &self,
        id: Uuid,
        viewing: &Viewing,
        request: &PlaybackRequest,
    ) -> Result<Playback, OpenError> {
        let mut players = request.device.players.iter();
        let untried = players.find(|player| {
            let mut failed = request.failed.iter();
            !failed.any(|one| one.player == player.name)
        });
        let untried = untried.ok_or(OpenError::Unplayable(vec![]))?;
        let mut original = original(id, untried.name.clone());
        original.details.extend(viewing.says());
        self.add(id, viewing, request, None, None).await?;
        self.replace(viewing, request).await;
        Ok(original)
    }

    /// What a film is read from, and the way to who has it if that is not this
    /// server.
    async fn find(
        &self,
        viewing: &Viewing,
    ) -> Result<(Input, Option<Film>), GetError> {
        let path = viewing.path.clone();
        let Some(file) = &viewing.from else {
            return Ok((path.into(), None));
        };
        let holder = Holder::Viewer {
            user: viewing.user,
            device: viewing.device,
            file: viewing.plays,
        };
        let film = self.origins.film(path, file, holder).await?;
        Ok((film.input(), Some(film)))
    }

    /// What is in the file that would play, for deciding whether it should.
    pub async fn look_into(
        &self,
        viewing: &Viewing,
    ) -> Result<MediaFacts, OpenError> {
        let (film, remote) = self.find(viewing).await?;
        let known = self.inspector.facts(viewing.plays, &film).await;
        known.map(|known| known.facts).map_err(|error| {
            let trouble = remote.as_ref().and_then(Film::trouble);
            match (trouble, error) {
                (Some(trouble), _) => GetError::from(trouble).into(),
                (_, InspectorError::Busy) => OpenError::Busy,
                (_, InspectorError::Store(error)) => error.into(),
                (_, error) => {
                    OpenError::Unavailable(std::io::Error::other(error))
                }
            }
        })
    }

    /// The file that plays when somebody's app asks for one. That changes only
    /// when the app asks how to play it.
    pub async fn plays(&self, viewer: Viewer) -> Result<Uuid, MediaError> {
        let known = lock(&self.standing_in).get(&viewer).copied();
        let plays = match known {
            Some(known) => known,
            None => {
                let found = self.store.stands_in(&viewer).await?;
                // Another request may have said something newer meanwhile.
                *lock(&self.standing_in).entry(viewer).or_insert(found)
            }
        };
        Ok(plays.unwrap_or(viewer.media_file_id))
    }

    fn start(&self, id: Uuid, viewing: &Viewing, session: Session) -> Saved {
        let saved = session.saved();
        let live = Live {
            viewer: viewing.viewer(),
            plays: viewing.plays,
            session,
            is_remote: viewing.from.is_some(),
            unplayed: Mutex::new(viewing.device),
            used: Mutex::new(Instant::now()),
            saved: Mutex::new(saved.clone()),
        };
        self.keep(id, live);
        saved
    }

    /// Ends what this device asked for and never began to play, except what is
    /// about to be `replaced`. Its viewer chose something else before the answer
    /// was there.
    async fn end_unplayed(
        &self,
        viewing: &Viewing,
        replaced: Option<Uuid>,
    ) -> Result<(), MediaError> {
        let left = |one: &Live| {
            one.viewer.user_id == viewing.user
                && one.viewer.media_file_id == viewing.media
                && viewing.device.is_some()
                && *lock(&one.unplayed) == viewing.device
        };
        let left: Vec<Uuid> = lock(&self.live)
            .iter()
            .filter(|(id, one)| Some(**id) != replaced && left(one))
            .map(|(id, _)| *id)
            .collect();
        for id in left {
            self.end(viewing.user, id).await?;
        }
        Ok(())
    }

    /// The stream that a new one takes over from.
    async fn replaced(
        &self,
        viewing: &Viewing,
        request: &PlaybackRequest,
    ) -> Result<Option<(Uuid, Arc<Live>)>, MediaError> {
        let Some(id) = request.replaces else {
            return Ok(None);
        };
        let old = self.live(id).await?;
        let old = old.filter(|one| one.viewer.user_id == viewing.user);
        Ok(old.map(|old| (id, old)))
    }

    /// An app that was ended cannot say what it leaves behind. That makes room
    /// for what the same device opens next.
    fn rest_what_was_left(&self, viewing: &Viewing, replaced: Option<Uuid>) {
        for (id, one) in lock(&self.live).iter() {
            let left = one.viewer.user_id == viewing.user
                && one.viewer.device_session_id == viewing.device
                && viewing.device.is_some()
                && Some(*id) != replaced;
            if left {
                one.session.rest(LEFT_AFTER, FORGET_AFTER);
            }
        }
    }

    fn keep(&self, id: Uuid, new: Live) -> Arc<Live> {
        let new = Arc::new(new);
        let mut live = lock(&self.live);
        let user = |one: &Live| one.viewer.user_id == new.viewer.user_id;
        let own = live.iter().filter(|(_, one)| user(one));
        if own.clone().count() >= STREAMS_PER_USER
            && let Some((oldest, _)) = own.max_by_key(|(_, one)| one.idle())
        {
            let oldest = *oldest;
            live.remove(&oldest);
        }
        live.insert(id, Arc::clone(&new));
        new
    }

    async fn add(
        &self,
        id: Uuid,
        viewing: &Viewing,
        request: &PlaybackRequest,
        plan: Option<&Plan>,
        stream: Option<&Saved>,
    ) -> Result<(), MediaError> {
        let other = viewing.plays != viewing.media;
        let plays = other.then_some(viewing.plays);
        self.store
            .add(NewPlayback {
                id,
                user_id: viewing.user,
                device_session_id: viewing.device,
                media_file_id: viewing.media,
                plays,
                request,
                plan,
                stream,
            })
            .await?;
        // What the app loads from now on is this one.
        lock(&self.standing_in).insert(viewing.viewer(), plays);
        Ok(())
    }

    /// Ends the playback a new one takes over from.
    async fn replace(&self, viewing: &Viewing, request: &PlaybackRequest) {
        if let Some(old) = request.replaces
            && let Err(error) = self.end(viewing.user, old).await
        {
            // It ends by itself once nobody asks for it.
            tracing::warn!(playback = %old, %error, "a playback was not closed");
        }
    }

    /// Ends a playback that its viewer has left. Whether this user had one by
    /// that name.
    pub async fn close(
        &self,
        user: Uuid,
        id: Uuid,
    ) -> Result<bool, MediaError> {
        let viewer = self.end(user, id).await?;
        let mut originals = lock(&self.originals);
        if let Some(load) = viewer.and_then(|one| originals.get_mut(&one)) {
            load.over = true;
        }
        Ok(viewer.is_some())
    }

    async fn end(
        &self,
        user: Uuid,
        id: Uuid,
    ) -> Result<Option<Viewer>, MediaError> {
        // In this order: a request in between would bring it back.
        let ended = self.store.end(id, user).await?;
        let mut live = lock(&self.live);
        if live.get(&id).is_some_and(|one| one.viewer.user_id == user) {
            live.remove(&id);
        }
        Ok(ended)
    }

    /// A part of a converted stream, by its name in the stream's playlists.
    pub async fn asset(
        &self,
        user: Uuid,
        media: Uuid,
        id: Uuid,
        name: &str,
    ) -> Result<Asset, AssetError> {
        let live = self.live(id).await?.ok_or(AssetError::Ended)?;
        if live.viewer.user_id != user || live.viewer.media_file_id != media {
            return Err(AssetError::Ended);
        }
        *lock(&live.used) = Instant::now();
        *lock(&live.unplayed) = None;
        let address = |name: &str| Relative(id).asset(name);
        let asset = match live.session.asset(name, &address).await {
            Ok(asset) => asset,
            Err(TrackError::NoSuchPiece) => return Err(AssetError::NotFound),
            Err(error) => {
                // One that its origin does not send is not broken.
                let is_away = live.is_remote
                    && matches!(error, TrackError::Unreadable(_));
                if !is_away {
                    self.note_failure(id, live.viewer, &error).await;
                }
                return Err(AssetError::Failed(error));
            }
        };
        if matches!(asset, Asset::Head(_)) {
            self.save(id, &live).await;
            // Another try works, so nobody has to look at it.
            lock(&self.broken)
                .retain(|file, one| *file != media || one.playback == id);
        }
        Ok(asset)
    }

    /// Remembers a film that broke, for whoever looks after the server.
    async fn note_failure(&self, id: Uuid, viewer: Viewer, error: &TrackError) {
        let theirs = matches!(
            error,
            // The player went on, or gets a smaller picture instead.
            TrackError::Abandoned
                | TrackError::TooSlow
                | TrackError::NoSuchPiece
        );
        let file = viewer.media_file_id;
        let known = lock(&self.broken).get(&file).map(|one| one.playback);
        if theirs || known == Some(id) {
            return;
        }
        tracing::warn!(playback = %id, %error, "a film cannot be converted");
        let watched = self.store.watched(&[(viewer, Some(id))], None).await;
        let watched = watched.ok().and_then(|mut all| all.pop());
        // A film that nobody can name any more needs nobody either.
        let Some((_, watched)) = watched else { return };
        let broken = Broken {
            playback: id,
            at: Utc::now(),
            file,
            library: watched.library,
            title: watched.title,
            user: watched.user,
            why: error.to_string(),
        };
        lock(&self.broken).insert(file, broken);
    }

    /// Films that broke in the last day and were not converted since, the
    /// latest last.
    pub fn broken(&self) -> Vec<Broken> {
        let mut broken = lock(&self.broken);
        broken.retain(|_, one| one.at > Utc::now() - KEEP_FOR);
        let mut all: Vec<_> = broken.values().cloned().collect();
        all.sort_by_key(|one| one.at);
        all
    }

    async fn live(&self, id: Uuid) -> Result<Option<Arc<Live>>, MediaError> {
        let find = || lock(&self.live).get(&id).cloned();
        if let Some(live) = find() {
            return Ok(Some(live));
        }
        let turn = Arc::clone(lock(&self.restoring).entry(id).or_default());
        let _turn = turn.lock().await;
        if let Some(live) = find() {
            return Ok(Some(live));
        }
        match self.store.stream(id).await? {
            Some(stored) => Ok(self.restore(id, stored).await),
            None => Ok(None),
        }
    }

    /// Goes on with a stream from before this server started.
    async fn restore(
        &self,
        id: Uuid,
        stored: StoredStream,
    ) -> Option<Arc<Live>> {
        let StoredStream {
            user_id,
            device_session_id,
            media_file_id,
            plays,
            path,
            stream,
        } = stored;
        let viewer = Viewer {
            user_id,
            device_session_id,
            media_file_id,
        };
        let is_remote = origins::is_remote(&path);
        let from = match is_remote {
            true => {
                let file = taken::remote_file(self.origins.pool(), plays);
                Some(file.await.ok()??)
            }
            false => None,
        };
        let viewing = Viewing {
            user: user_id,
            device: device_session_id,
            media: media_file_id,
            plays,
            path,
            from,
            defaults: PlaybackDefaults::default(),
        };
        let (film, _) = self.find(&viewing).await.ok()?;
        let known = self.inspector.facts(plays, &film).await.ok()?;
        let now = self.routes.now(&viewing.path).await;
        let files = match is_remote {
            true => Vec::new(),
            false => beside(&viewing.path).await,
        };
        let source = source(film, &known, files);
        match Session::restore(source, stream.clone(), &now) {
            Ok(session) => {
                tracing::info!(playback = %id, "a stream goes on");
                let live = Live {
                    viewer,
                    plays,
                    session,
                    is_remote,
                    unplayed: Mutex::default(),
                    used: Mutex::new(Instant::now()),
                    saved: Mutex::new(stream),
                };
                Some(self.keep(id, live))
            }
            Err(error) => {
                tracing::info!(playback = %id, %error, "a stream cannot go on");
                None
            }
        }
    }

    /// Remembers what the player has by now.
    async fn save(&self, id: Uuid, live: &Live) {
        let now = live.session.saved();
        if *lock(&live.saved) == now {
            return;
        }
        match self.store.save_stream(id, &now).await {
            Ok(()) => *lock(&live.saved) = now,
            Err(error) => {
                tracing::warn!(playback = %id, %error, "a stream was not saved");
            }
        }
    }

    /// A subtitle track as a file, for players that load it beside `film`.
    /// `None` when there is none, or it cannot be read.
    pub async fn subtitles(
        &self,
        media: Uuid,
        film: PathBuf,
        choice: SubtitleChoice,
        format: SubtitleFormat,
    ) -> Option<String> {
        // No player is told to ask for any of a film that is elsewhere. All
        // of it would have to be read for its words.
        if origins::is_remote(&film) {
            return None;
        }
        let known = self.inspector.facts(media, &film).await.ok()?;
        let reading = self.documents.read(film, known.facts, choice);
        reading.await?.write(format)
    }

    /// Devices that told what they can play.
    pub async fn devices(&self) -> Result<Vec<KnownDevice>, MediaError> {
        self.store.devices().await
    }

    /// How the library would play on one of them. Files are only named where
    /// `reader` may see them.
    pub async fn coverage(
        &self,
        device: Uuid,
        defaults: PlaybackDefaults,
        reader: &AuthorizedCorpus,
    ) -> Result<Option<PlaybackCoverage>, MediaError> {
        let devices = self.store.devices().await?;
        match devices.into_iter().find(|one| one.id == device) {
            Some(known) => {
                let now = self.routes.now(Path::new("")).await.idle();
                let device = known.device;
                coverage(&self.inspector, now, device, defaults, reader)
                    .await
                    .map(Some)
            }
            None => Ok(None),
        }
    }

    /// Counts someone who loads an original until the answer is dropped.
    /// `None` when an administrator stopped them.
    pub fn loads(self: &Arc<Self>, viewer: Viewer) -> Option<Loading> {
        if self.is_stopped(&viewer) {
            return None;
        }
        let mut originals = lock(&self.originals);
        let load = originals.entry(viewer).or_insert_with(|| Load {
            open: 0,
            used: Instant::now(),
            over: false,
            stop: CancellationToken::new(),
        });
        load.open += 1;
        load.over = false;
        Some(Loading {
            playbacks: Arc::clone(self),
            viewer,
            stop: load.stop.clone(),
        })
    }

    /// Ends what someone watches, for an administrator who can see it. `None`
    /// when nobody watches that any more, and otherwise who it was and what.
    pub async fn stop(
        &self,
        reader: Uuid,
        key: WatchingKey,
    ) -> Result<Option<Watched>, MediaError> {
        let viewer = Viewer {
            user_id: key.user,
            device_session_id: key.device,
            media_file_id: key.file,
        };
        let watching = self.viewers();
        let watching = watching.into_iter().find(|(one, _)| *one == viewer);
        let Some((_, stream)) = watching else {
            return Ok(None);
        };
        let asked = [(viewer, stream.map(|(id, _)| id))];
        let mut watched = self.store.watched(&asked, Some(reader)).await?;
        let Some((_, watched)) = watched.pop() else {
            return Ok(None);
        };
        self.end_for(&[viewer]).await?;
        Ok(Some(watched))
    }

    /// Ends whatever anybody watches, before a server forgets all of them.
    pub async fn stop_all(&self) -> Result<(), MediaError> {
        self.stories.clear();
        let mut all: Vec<_> = lock(&self.originals).keys().copied().collect();
        all.extend(lock(&self.live).values().map(|one| one.viewer));
        self.end_for(&all).await
    }

    async fn end_for(&self, viewers: &[Viewer]) -> Result<(), MediaError> {
        // First of all: a request in between would bring it back.
        let now = Instant::now();
        lock(&self.stopped).extend(viewers.iter().map(|one| (*one, now)));
        for viewer in viewers {
            self.stories.forget(viewer.user_id);
        }
        let streams: Vec<(Uuid, Uuid)> = lock(&self.live)
            .iter()
            .filter(|(_, one)| viewers.contains(&one.viewer))
            .map(|(id, one)| (*id, one.viewer.user_id))
            .collect();
        for (id, user) in streams {
            self.end(user, id).await?;
        }
        let mut originals = lock(&self.originals);
        for viewer in viewers {
            if let Some(load) = originals.get_mut(viewer) {
                load.over = true;
                load.stop.cancel();
                load.stop = CancellationToken::new();
            }
        }
        Ok(())
    }

    pub(crate) fn story_routes(&self) -> &Routes {
        &self.routes
    }

    pub(crate) fn is_stopped(&self, viewer: &Viewer) -> bool {
        let stopped = lock(&self.stopped);
        let at = stopped.get(viewer);
        at.is_some_and(|at| at.elapsed() < STOPPED_FOR)
    }

    /// Who watches what now, what is done for them, and with what, as far as
    /// `reader` may know.
    pub async fn activity(
        &self,
        reader: Uuid,
    ) -> Result<PlaybackActivity, MediaError> {
        let watching = self.watching(Some(reader)).await?;
        Ok(PlaybackActivity {
            watching: watching.into_iter().map(|(_, one)| one).collect(),
            conversions: self.routes.conversions() as u32,
            room: self.routes.room(),
            converters: self.routes.converters(),
            testing: *self.retest.borrow() || self.routes.is_testing(),
            limits: self.routes.limits(),
        })
    }

    /// Everybody who watches something that `reader` may know of. Without a
    /// reader it is really everybody.
    async fn watching(
        &self,
        reader: Option<Uuid>,
    ) -> Result<Vec<(Viewer, Watching)>, MediaError> {
        let viewers = self.viewers();
        let asked = viewers.iter().map(|(viewer, stream)| {
            (*viewer, stream.as_ref().map(|(id, _)| *id))
        });
        let asked = asked.collect::<Vec<_>>();
        let watched = self.store.watched(&asked, reader).await?;
        let watching = watched.into_iter().map(|(n, one)| {
            let stream = viewers[n].1.as_ref().map(|(_, live)| &live.session);
            let picture = stream.map_or(0, Session::picture);
            let facts = one.facts.as_ref();
            let told = summary(one.plan.as_ref(), facts, picture);
            let watching = Watching {
                key: Some(key(&viewers[n].0)),
                media: one.media,
                backdrop: one.backdrop,
                user: one.user,
                device: one.device,
                platform: one.platform,
                title: one.title,
                position: one.position,
                duration: facts.and_then(|facts| facts.duration),
                plays: told.plays,
                converted: told.converted,
                why: told.why,
                speed: stream.and_then(Session::speed),
                bit_rate: told.bit_rate,
            };
            (viewers[n].0, watching)
        });
        Ok(watching.collect())
    }

    /// Whether what is watched is written down.
    pub fn record(&self, record: bool) {
        self.records.store(record, Ordering::Relaxed);
    }

    /// Writes down what everybody watches at the moment.
    async fn write_down(&self) -> Result<(), MediaError> {
        let last = lock(&self.written).replace(Instant::now());
        if !self.records.load(Ordering::Relaxed) {
            return Ok(());
        }
        // After a pause of the whole machine nobody has watched for hours.
        let elapsed = last.map_or(TIDY_EVERY, |last| last.elapsed());
        let elapsed = elapsed.min(TIDY_EVERY * 2).as_secs_f64();
        for (viewer, one) in self.watching(None).await? {
            let seen = Seen {
                viewer,
                file: self.plays(viewer).await?,
                position: one.position,
                duration: one.duration,
                plays: one.plays,
                converted: one.converted,
                why: one.why,
                bit_rate: one.bit_rate.and_then(|rate| rate.try_into().ok()),
            };
            self.viewings.record(&seen, elapsed).await?;
        }
        Ok(())
    }

    pub(crate) fn allow_cue_report(&self, account: Uuid) -> bool {
        lock(&self.cue_reports).allow(account, Instant::now())
    }

    /// Automatic retention waits for direct readers and converted streams,
    /// including devices that are still playing their most recent download.
    pub(crate) fn watching_file(&self, file: Uuid) -> bool {
        lock(&self.originals).iter().any(|(viewer, load)| {
            viewer.media_file_id == file && load.goes_on()
        }) || lock(&self.live).values().any(|live| {
            live.viewer.media_file_id == file && live.idle() < AWAY_AFTER
        })
    }

    /// Discretionary file reads yield to a viewer or a converter. Avoid
    /// allocating a viewer list or consulting the database on every poll.
    pub(super) fn marker_block(
        &self,
    ) -> Option<ferrex_core::api::types::playback::markers::MarkerWorker> {
        use ferrex_core::api::types::playback::markers::MarkerWorker;
        if self.routes.is_testing() {
            Some(MarkerWorker::Testing)
        } else if self.routes.conversions() != 0 {
            Some(MarkerWorker::Converting)
        } else if lock(&self.originals).values().any(|load| load.goes_on())
            || lock(&self.live)
                .values()
                .any(|live| live.idle() < AWAY_AFTER)
        {
            Some(MarkerWorker::Playback)
        } else {
            None
        }
    }

    /// Who is watching, with the stream that plays unless it is the original.
    fn viewers(&self) -> Vec<(Viewer, Option<(Uuid, Arc<Live>)>)> {
        let mut viewers = BTreeMap::new();
        for (viewer, load) in lock(&self.originals).iter() {
            if load.goes_on() {
                viewers.insert(*viewer, None);
            }
        }
        // An app that plays a stream may load a little of the original too, to
        // measure the connection. If it has two streams, the newer one plays.
        let mut streams = Vec::new();
        for (id, one) in lock(&self.live).iter() {
            if one.idle() < AWAY_AFTER {
                streams.push((*id, Arc::clone(one)));
            }
        }
        streams.sort_by_key(|(id, _)| *id);
        let streams = streams.into_iter();
        viewers.extend(streams.map(|one| (one.1.viewer, Some(one))));
        viewers.into_iter().collect()
    }

    /// Sets what may be converted for films that are opened from now on.
    pub fn limit(&self, limits: ConversionLimits) {
        self.routes.limit(limits);
    }

    /// The limits that an earlier version kept in the database.
    pub async fn earlier_limits(&self) -> Result<ConversionLimits, MediaError> {
        self.store.limits().await
    }

    /// Has the hardware tried once more. Not while it is in use: both would be
    /// slowed down.
    pub fn test_again(&self) -> bool {
        let free = self.routes.conversions() == 0;
        if free {
            self.retest.send_replace(true);
        }
        free
    }

    /// Stops and forgets what nobody is watching.
    async fn tidy(&self) {
        lock(&self.originals).retain(|_, load| load.open > 0 || load.goes_on());
        lock(&self.stopped).retain(|_, at| at.elapsed() < STOPPED_FOR);
        {
            let mut standing_in = lock(&self.standing_in);
            if standing_in.len() > REMEMBERED {
                standing_in.clear();
            }
        }
        let mut used = Vec::new();
        lock(&self.live).retain(|id, live| {
            live.session.rest(STOP_AFTER, FORGET_AFTER);
            let idle = live.idle();
            if idle < TIDY_EVERY * 2 {
                used.push(*id);
            }
            idle < FORGET_AFTER
        });
        lock(&self.restoring).retain(|_, turn| Arc::strong_count(turn) > 1);
        let stored = async {
            if !used.is_empty() {
                self.store.used(&used).await?;
            }
            self.store.forget_unused_since(Utc::now() - KEEP_FOR).await
        };
        if let Err(error) = stored.await {
            tracing::warn!(%error, "playbacks were not updated");
        }
        if let Err(error) = self.write_down().await {
            tracing::warn!(%error, "what is watched was not written down");
        }
    }
}

fn key(viewer: &Viewer) -> WatchingKey {
    WatchingKey {
        user: viewer.user_id,
        device: viewer.device_session_id,
        file: viewer.media_file_id,
    }
}

const TIDY_EVERY: Duration = Duration::from_secs(20);

/// Looks after the playbacks until the server stops, and then ends their
/// converters.
pub fn spawn(
    playbacks: Arc<Playbacks>,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TIDY_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                _ = tick.tick() => playbacks.tidy().await,
            }
        }
        lock(&playbacks.live).clear();
    })
}

/// Finds out what this machine's hardware can do, unless that is known
/// already, and again whenever someone asks for it or something else had kept
/// the machine busy. Until it is known the processor converts.
pub fn explore(
    playbacks: Arc<Playbacks>,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let Playbacks {
            routes,
            survey,
            retest,
            ..
        } = &*playbacks;
        let explore = async {
            routes.explore(survey).await;
            let mut asked = retest.subscribe();
            loop {
                let asked = async {
                    let _ = asked.wait_for(|asked| *asked).await;
                };
                let doubtful =
                    routes.survey().is_some_and(|one| one.was_disturbed());
                tokio::select! {
                    () = asked => {
                        routes.explore_again(survey).await;
                        retest.send_replace(false);
                    }
                    () = routes.explore_in_quiet(survey), if doubtful => {}
                }
            }
        };
        if shutdown.run_until_cancelled(explore).await.is_none() {
            Routes::leave_off(survey).await;
        }
    })
}

fn source(film: Input, known: &Facts, files: Vec<Beside>) -> Source<'_> {
    Source {
        film,
        facts: &known.facts,
        keyframes: known.keyframes.as_ref(),
        files,
    }
}

/// The same request from a device whose players take no subtitles beside the
/// picture. Where there are only those inside a film that is elsewhere, all of
/// it would have to be read for them.
fn without_files(request: &PlaybackRequest) -> PlaybackRequest {
    let mut request = request.clone();
    for player in &mut request.device.players {
        player.subtitle_files.clear();
    }
    request
}

/// The subtitle files that belong to a film.
async fn beside(film: &Path) -> Vec<Beside> {
    let film = film.to_owned();
    let find = move || subtitles::find(&film);
    tokio::task::spawn_blocking(find).await.unwrap_or_default()
}

/// Where a player finds the parts of a playback, relative to the address of
/// the original. The way to it may have a prefix the server does not know of.
struct Relative(Uuid);

impl Addresses for Relative {
    fn asset(&self, name: &str) -> String {
        format!("?transcode_session={}&asset={name}", self.0)
    }

    fn subtitles(
        &self,
        choice: &SubtitleChoice,
        format: SubtitleFormat,
    ) -> String {
        let format = match format {
            SubtitleFormat::Ass => "ass",
            SubtitleFormat::Srt => "srt",
            SubtitleFormat::WebVtt | SubtitleFormat::Unknown => "webvtt",
        };
        // Names of files have a dot, so that no number is one.
        let name = match choice {
            SubtitleChoice::Off => String::new(),
            SubtitleChoice::Track(index) => index.to_string(),
            SubtitleChoice::File(name) => {
                let name = byte_serialize(name.as_bytes());
                // Not everyone takes a plus for a space.
                name.collect::<String>().replace('+', "%20")
            }
        };
        format!("?subtitle={name}&format={format}")
    }
}

/// The answer for a file nothing is known about.
fn original(session: Uuid, player: String) -> Playback {
    Playback {
        session,
        player,
        method: Method::Original,
        stream: None,
        note: None,
        details: Vec::new(),
        reasons: Vec::new(),
        source: None,
        video: None,
        audio: Vec::new(),
        subtitles: Vec::new(),
        subtitle: None,
        qualities: vec![Quality::Original],
        original: None,
        sources: Vec::new(),
        starts_at: None,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
