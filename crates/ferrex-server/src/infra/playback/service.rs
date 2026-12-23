//! Films being played: what each viewer was given, and the converted streams
//! behind it.

use super::{
    coverage::coverage,
    documents::Documents,
    inspector::{Inspector, InspectorError},
};
use chrono::{Duration as Interval, Utc};
use ferrex_core::{
    api::types::playback::PlaybackCoverage,
    database::repositories::{
        media_inspections::Facts,
        playbacks::{
            KnownDevice, NewPlayback, Playbacks as Store, StoredStream,
        },
    },
    error::MediaError,
};
use ferrex_model::playback::{
    defaults::PlaybackDefaults,
    device::SubtitleFormat,
    plan::{
        Method, Playback, PlaybackRequest, Quality, Reason, SubtitleChoice,
    },
};
use ferrex_transcode::{
    answer::{Addresses, answer},
    engine::{Asset, Saved, Session, Source, TrackError},
    hardware::Routes,
    inspect::InspectError,
    plan::{Situation, plan},
    subtitles::{self, Beside},
};
use sqlx::PgPool;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;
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

#[derive(Debug)]
pub struct Playbacks {
    inspector: Arc<Inspector>,
    store: Store,
    routes: Routes,
    documents: Documents,
    live: Mutex<HashMap<Uuid, Arc<Live>>>,
    /// A player asks for picture and sound at once. The first of them brings
    /// a stream back after a restart, and the other waits for it.
    restoring: Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
}

/// A converted stream with someone watching.
#[derive(Debug)]
struct Live {
    user: Uuid,
    media: Uuid,
    session: Session,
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

/// Who wants to watch, and what.
#[derive(Debug, Clone)]
pub struct Viewing {
    pub user: Uuid,
    pub device: Option<Uuid>,
    pub media: Uuid,
    pub path: PathBuf,
    /// What they usually hear and read.
    pub defaults: PlaybackDefaults,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("nothing can play this file on this device")]
    Unplayable(Vec<Reason>),
    #[error("the request names no player")]
    NoPlayer,
    #[error("the file is not there: {0}")]
    Unavailable(std::io::Error),
    #[error("too many files are being inspected")]
    Busy,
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
        pool: PgPool,
    ) -> Self {
        Self {
            inspector,
            store: Store::new(pool),
            routes,
            documents: Documents::new(),
            live: Mutex::default(),
            restoring: Mutex::default(),
        }
    }

    /// Decides how a film is played, and gets it going.
    pub async fn open(
        &self,
        viewing: Viewing,
        request: PlaybackRequest,
    ) -> Result<Playback, OpenError> {
        let id = Uuid::now_v7();
        if request.device.players.is_empty() {
            return Err(OpenError::NoPlayer);
        }
        let looked = self.inspector.facts(viewing.media, &viewing.path).await;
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
                // A player may understand what FFprobe does not.
                let mut players = request.device.players.iter();
                let untried = players.find(|player| {
                    let mut failed = request.failed.iter();
                    !failed.any(|one| one.player == player.name)
                });
                let untried = untried.ok_or(OpenError::Unplayable(vec![]))?;
                tracing::info!(media = %viewing.media, %error,
                    "playing a file that could not be inspected");
                let original = original(id, untried.name.clone());
                self.add(id, &viewing, &request, None, None).await?;
                self.replace(&viewing, &request).await;
                return Ok(original);
            }
        };
        let files = beside(&viewing.path).await;
        let situation = Situation {
            facts: &known.facts,
            keyframes: known.keyframes.as_ref(),
            files: &files,
            defaults: &viewing.defaults,
            request: &request,
        };
        let old = self.pause(&viewing, &request);
        self.end_unplayed(&viewing, request.replaces).await?;
        let now = self.routes.now(&viewing.path).await;
        let plan = plan(&situation, &now)
            .map_err(|refused| OpenError::Unplayable(refused.reasons))?;
        if let (Some(stream), Some((id, old))) = (&plan.stream, old)
            && request.still_playing
            && old.media == viewing.media
            && old.session.is(stream)
        {
            return Ok(answer(id, &situation, &plan, &now, &Relative(id)));
        }
        let saved = match &plan.stream {
            Some(stream) => {
                let start = request.position.unwrap_or(0.0).max(0.0) * 1000.0;
                let session = Session::new(
                    source(viewing.path.clone(), &known, files.clone()),
                    stream.clone(),
                    &now,
                );
                let session =
                    session.map_err(|_| OpenError::Unplayable(vec![]))?;
                session.prepare(start as u64);
                Some(self.start(id, &viewing, session))
            }
            None => None,
        };
        let added = self
            .add(id, &viewing, &request, Some(&plan), saved.as_ref())
            .await;
        if let Err(error) = added {
            // Nobody would ever ask for it.
            lock(&self.live).remove(&id);
            return Err(error.into());
        }
        self.replace(&viewing, &request).await;
        tracing::info!(playback = %id, media = %viewing.media,
            player = %plan.player, method = ?plan.method,
            reasons = ?plan.reasons, "playback opened");
        Ok(answer(id, &situation, &plan, &now, &Relative(id)))
    }

    fn start(&self, id: Uuid, viewing: &Viewing, session: Session) -> Saved {
        let saved = session.saved();
        let live =
            self.keep(id, viewing.user, viewing.media, session, saved.clone());
        *lock(&live.unplayed) = viewing.device;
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
            (one.user, one.media) == (viewing.user, viewing.media)
                && viewing.device.is_some()
                && *lock(&one.unplayed) == viewing.device
        };
        let left: Vec<Uuid> = lock(&self.live)
            .iter()
            .filter(|(id, one)| Some(**id) != replaced && left(one))
            .map(|(id, _)| *id)
            .collect();
        for id in left {
            self.close(viewing.user, id).await?;
        }
        Ok(())
    }

    /// Stops converting what is about to be replaced, so that the new stream
    /// can use the whole machine. It goes on if it is not replaced after all.
    fn pause(
        &self,
        viewing: &Viewing,
        request: &PlaybackRequest,
    ) -> Option<(Uuid, Arc<Live>)> {
        let id = request.replaces?;
        let old = lock(&self.live).get(&id).cloned();
        let old = old.filter(|one| one.user == viewing.user)?;
        old.session.rest(Duration::ZERO, FORGET_AFTER);
        Some((id, old))
    }

    fn keep(
        &self,
        id: Uuid,
        user: Uuid,
        media: Uuid,
        session: Session,
        saved: Saved,
    ) -> Arc<Live> {
        let new = Arc::new(Live {
            user,
            media,
            session,
            unplayed: Mutex::default(),
            used: Mutex::new(Instant::now()),
            saved: Mutex::new(saved),
        });
        let mut live = lock(&self.live);
        let own = live.iter().filter(|(_, one)| one.user == user);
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
        plan: Option<&ferrex_transcode::plan::Plan>,
        stream: Option<&Saved>,
    ) -> Result<(), MediaError> {
        self.store
            .add(NewPlayback {
                id,
                user_id: viewing.user,
                device_session_id: viewing.device,
                media_file_id: viewing.media,
                request,
                plan,
                stream,
            })
            .await
    }

    /// Ends the playback a new one takes over from.
    async fn replace(&self, viewing: &Viewing, request: &PlaybackRequest) {
        if let Some(old) = request.replaces
            && let Err(error) = self.close(viewing.user, old).await
        {
            // It ends by itself once nobody asks for it.
            tracing::warn!(playback = %old, %error, "a playback was not closed");
        }
    }

    /// Ends a playback. Whether this user had one by that name.
    pub async fn close(
        &self,
        user: Uuid,
        id: Uuid,
    ) -> Result<bool, MediaError> {
        // In this order: a request in between would bring it back.
        let ended = self.store.end(id, user).await?;
        let mut live = lock(&self.live);
        if live.get(&id).is_some_and(|one| one.user == user) {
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
        if live.user != user || live.media != media {
            return Err(AssetError::Ended);
        }
        *lock(&live.used) = Instant::now();
        *lock(&live.unplayed) = None;
        let asset = live
            .session
            .asset(name, &|name| Relative(id).asset(name))
            .await
            .map_err(|error| match error {
                TrackError::NoSuchPiece => AssetError::NotFound,
                error => AssetError::Failed(error),
            })?;
        if matches!(asset, Asset::Head(_)) {
            self.save(id, &live).await;
        }
        Ok(asset)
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
            media_file_id,
            path,
            stream,
        } = stored;
        let known = self.inspector.facts(media_file_id, &path).await.ok()?;
        let now = self.routes.now(&path).await;
        let files = beside(&path).await;
        let source = source(path, &known, files);
        match Session::restore(source, stream.clone(), &now) {
            Ok(session) => {
                tracing::info!(playback = %id, "a stream goes on");
                Some(self.keep(id, user_id, media_file_id, session, stream))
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
        let known = self.inspector.facts(media, &film).await.ok()?;
        let reading = self.documents.read(film, known.facts, choice);
        reading.await?.write(format)
    }

    /// Devices that told what they can play.
    pub async fn devices(&self) -> Result<Vec<KnownDevice>, MediaError> {
        self.store.devices().await
    }

    /// How the library would play on one of them.
    pub async fn coverage(
        &self,
        device: Uuid,
    ) -> Result<Option<PlaybackCoverage>, MediaError> {
        let devices = self.store.devices().await?;
        match devices.into_iter().find(|one| one.id == device) {
            Some(known) => {
                let now = self.routes.now(Path::new("")).await.idle();
                coverage(&self.inspector, now, known.device).await.map(Some)
            }
            None => Ok(None),
        }
    }

    /// Stops and forgets what nobody is watching.
    async fn tidy(&self) {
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

/// Finds out what this machine's hardware can do, unless the file at `known`
/// says so already. Until then the processor converts.
pub fn explore(
    playbacks: &Playbacks,
    known: PathBuf,
    shutdown: CancellationToken,
) -> JoinHandle<()> {
    let routes = playbacks.routes.clone();
    tokio::spawn(async move {
        let explore = routes.explore(&known);
        shutdown.run_until_cancelled(explore).await;
    })
}

fn source(path: PathBuf, known: &Facts, files: Vec<Beside>) -> Source<'_> {
    Source {
        path,
        facts: &known.facts,
        keyframes: known.keyframes.as_ref(),
        files,
    }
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
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
