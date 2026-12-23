//! One track of a stream, made while a player asks for it.
//!
//! A run of FFmpeg starts at the piece that was asked for and carries on from
//! there. It waits when it is far enough ahead, and a request for something
//! it will not reach soon replaces it with a new run.

use super::{
    command::{DECODE_LEAD_MS, HEAD_START_MS, Job, Work},
    fragments::{FragmentError, Head, Part, Reader, Sample},
    grid::Grid,
    pieces::{Cut, Cutter, Kind},
    silence::silence,
};
use crate::{
    hardware::{Busy, Routes},
    keyframes::KeyframeIndex,
    subtitles::{Beside, Pictures},
    tools::{Features, complaint, read_tail},
};
use bytes::Bytes;
use ferrex_model::playback::facts::MediaFacts;
use futures_util::{Stream, StreamExt, stream};
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    pin::pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{OnceCell, watch},
    task::{AbortHandle, spawn_blocking},
};

#[derive(Debug, Clone, thiserror::Error)]
pub enum TrackError {
    #[error("FFmpeg could not start: {0}")]
    Start(Arc<io::Error>),
    #[error("FFmpeg stopped: {0}")]
    Stopped(String),
    #[error("FFmpeg made nothing for {} seconds", PATIENCE.as_secs())]
    Stalled,
    /// Pieces made now would not fit those the player already has.
    #[error("a later run described the track differently")]
    Changed,
    /// The player has moved on to another part of the film.
    #[error("this part is no longer being made")]
    Abandoned,
    #[error("there is no such piece")]
    NoSuchPiece,
    #[error("the file can no longer be read: {0}")]
    Unreadable(Arc<io::Error>),
    /// The player waits for more than it watches. A smaller picture would do
    /// better.
    #[error("the film is converted too slowly")]
    TooSlow,
}

const NOTHING: &str = "it wrote nothing";

/// How long a run may take to produce anything while someone waits. Less than
/// any app waits, so that it hears what is wrong.
const PATIENCE: Duration = Duration::from_secs(20);
/// Media kept ahead of the player, whatever its length.
const AHEAD_BYTES: usize = 96 << 20;
/// Media kept behind it, for a player that asks again.
const KEPT_BEHIND: usize = 2;
/// mpv has FFmpeg read a stream. That counts time from when the first picture
/// is decoded, expects each piece as long after it as the playlist says, and
/// skips a keyframe that is decoded any earlier. None is while the first
/// picture is this much too early.
const EARLY_MS: u64 = 500;
/// FFmpeg wants to see this many pictures before it plays a stream, and then
/// some, if it need not find out how often they come.
const PICTURES_SEEN: usize = 6;
/// The sound that goes with them, however short its blocks.
const SOUNDS_HEARD: usize = 24;
/// The speed of a conversion is judged over this much time.
const JUDGED_OVER: Duration = Duration::from_secs(10);
/// A run that made this much film could have made the rest too. Something
/// else must have ended it.
const PROVEN_MS: u64 = 60_000;

/// What all tracks of a stream share.
#[derive(Debug)]
pub(crate) struct Setup {
    /// The stream's number, for `routes`.
    pub stream: u64,
    pub routes: Routes,
    pub features: Arc<Features>,
    pub film: Arc<Film>,
    /// Counted from the start of the film, like the grid.
    pub keyframes: Option<KeyframeIndex>,
    pub grid: Grid,
    /// See [`Stream::one_variant`](crate::plan::Stream::one_variant).
    pub one_variant: bool,
}

/// The film a stream is made from.
#[derive(Debug)]
pub(super) struct Film {
    pub path: PathBuf,
    pub facts: MediaFacts,
    /// Subtitles beside it.
    pub files: Vec<Beside>,
}

#[derive(Debug)]
pub(crate) struct Track {
    setup: Arc<Setup>,
    work: Work,
    /// The head players already have, from before the server restarted.
    given: Option<u64>,
    /// Subtitles to draw into this picture, once a run needed them.
    words: OnceCell<Option<Arc<Pictures>>>,
    /// A block of silence, once this soundtrack needed one.
    silence: OnceCell<Option<Sample>>,
    head: watch::Sender<Option<Head>>,
    state: Mutex<State>,
}

#[derive(Debug)]
struct State {
    pieces: BTreeMap<usize, Arc<Piece>>,
    /// The piece a player begins with that has yet to begin.
    begins: Option<usize>,
    run: Option<Run>,
    runs: u64,
    failure: Option<TrackError>,
    used: Instant,
}

impl State {
    /// Ends the run, and the wait for anything it has not made yet.
    fn end_run(&mut self, why: &TrackError) {
        self.run = None;
        self.pieces.retain(|_, piece| {
            let done = piece.is_done();
            if !done {
                piece.finish(Err(why.clone()));
            }
            done
        });
    }
}

#[derive(Debug)]
struct Run {
    number: u64,
    /// The piece it began with.
    first: usize,
    /// The piece it is working on.
    next: usize,
    wanted: watch::Sender<usize>,
    task: AbortHandle,
    busy: Option<Busy>,
    /// How many times faster than the film it is, once that shows.
    speed: Option<f64>,
}

impl Drop for Run {
    fn drop(&mut self) {
        // Ends its FFmpeg too.
        self.task.abort();
    }
}

/// How fast FFmpeg makes film.
#[derive(Debug, Default)]
struct Pace {
    /// Since when it has not had to wait, and where in the film it was then.
    since: Option<(Instant, u64)>,
    /// How often in a row it was slower than the film.
    slow: u32,
    /// All it did without waiting: the time, and the film in milliseconds.
    done: (Duration, u64),
}

impl Pace {
    /// Counts what was done until `now`, with the film made up to `made_ms`.
    /// Returns how many times faster than the film that was.
    fn count(&mut self, now: Instant, made_ms: u64) -> f64 {
        let (since, from_ms) = self.since.take().unwrap_or((now, made_ms));
        let (time, film) = (now - since, made_ms.saturating_sub(from_ms));
        self.done.0 += time;
        self.done.1 += film;
        times_faster(film, time)
    }

    fn speed(&self) -> Option<f64> {
        let (time, film) = self.done;
        (time >= Duration::from_secs(1)).then(|| times_faster(film, time))
    }
}

fn times_faster(film_ms: u64, time: Duration) -> f64 {
    film_ms as f64 / 1000.0 / time.as_secs_f64().max(0.001)
}

/// How one FFmpeg of a run ended.
enum End {
    /// Nothing more is left of this track.
    Film,
    /// It made all it could, and another one has to go on with this piece.
    Span(usize),
    /// The picture it was to start with was missing.
    Missed,
    /// The picture of the film was over before it could start.
    Over,
}

impl Track {
    pub(crate) fn new(
        setup: Arc<Setup>,
        work: Work,
        given: Option<u64>,
    ) -> Self {
        Self {
            setup,
            work,
            given,
            words: OnceCell::new(),
            silence: OnceCell::new(),
            head: watch::Sender::new(None),
            state: Mutex::new(State {
                pieces: BTreeMap::new(),
                begins: None,
                run: None,
                runs: 0,
                failure: None,
                used: Instant::now(),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kind(&self) -> Kind {
        if self.work.is_picture() {
            Kind::Picture
        } else {
            Kind::Sound
        }
    }

    /// Film kept ready beyond what the player asked for. A copy is made far
    /// faster than it is watched and needs little.
    fn ahead_ms(&self) -> u64 {
        match self.work {
            Work::EncodePicture { .. } => 40_000,
            _ => 15_000,
        }
    }

    /// Film a run covers in about the time it takes to start another.
    fn reach_ms(&self) -> u64 {
        match self.work {
            Work::EncodePicture { .. } => 8_000,
            _ => 40_000,
        }
    }

    /// What a player needs before the first piece. Nothing but a run can tell,
    /// so one is started at `near`, where the player is likely to begin.
    pub(crate) async fn head(
        self: &Arc<Self>,
        near: usize,
    ) -> Result<Head, TrackError> {
        let mut known = self.head.subscribe();
        let mut at = near;
        loop {
            if let Some(head) = known.borrow_and_update().clone() {
                return Ok(head);
            }
            let piece = self.piece(at)?;
            let mut content = piece.content.subscribe();
            let end = tokio::select! {
                _ = known.wait_for(Option::is_some) => continue,
                ended = content.wait_for(|content| content.end.is_some()) => {
                    ended.ok().and_then(|content| content.end.clone())
                }
            };
            at = match end {
                // Everything arrived before this task looked again.
                _ if self.head.borrow().is_some() => at,
                // The track ends before this piece, but surely not before
                // the first.
                Some(Ok(())) if at > 0 => 0,
                // The player also asked for another part of the film.
                Some(Err(TrackError::Abandoned)) => {
                    self.running_at().ok_or(TrackError::Abandoned)?
                }
                Some(Err(error)) => return Err(error),
                _ => return Err(TrackError::Stopped(NOTHING.into())),
            };
        }
    }

    /// The piece the current run is working on.
    fn running_at(&self) -> Option<usize> {
        let last = self.setup.grid.len() - 1;
        self.state().run.as_ref().map(|run| run.next.min(last))
    }

    /// Piece `n`, which may still be on its way.
    pub(crate) fn piece(
        self: &Arc<Self>,
        n: usize,
    ) -> Result<Arc<Piece>, TrackError> {
        let grid = &self.setup.grid;
        if n >= grid.len() {
            return Err(TrackError::NoSuchPiece);
        }
        let mut state = self.state();
        state.used = Instant::now();
        if let Some(run) = &state.run {
            run.wanted.send_replace(n);
        }
        if let Some(piece) = state.pieces.get(&n) {
            return Ok(Arc::clone(piece));
        }
        if let Some(TrackError::TooSlow) = state.failure {
            return Err(TrackError::TooSlow);
        }
        let soon = state.run.as_ref().is_some_and(|run| {
            n >= run.next
                && grid.start_ms(n) - grid.start_ms(run.next) <= self.reach_ms()
        });
        if !soon {
            self.start_run(&mut state, n);
        }
        let piece = Arc::new(Piece::default());
        state.pieces.insert(n, Arc::clone(&piece));
        Ok(piece)
    }

    /// Expects a player that reads streams with FFmpeg to begin with piece `n`.
    pub(crate) fn begins_at(&self, n: usize) {
        self.state().begins = Some(n).filter(|n| *n > 0);
    }

    /// What such a player gets for piece `n` if it is only there to see what the
    /// stream holds. FFmpeg reads the beginning of a stream for that, wherever
    /// the viewer begins, and shows nothing of it. The start of the piece they
    /// begin with does as well, and is being made anyway.
    pub(crate) async fn look(
        self: &Arc<Self>,
        n: usize,
    ) -> Result<Option<Arc<Piece>>, TrackError> {
        let begins = {
            let mut state = self.state();
            state.begins = state.begins.filter(|_| n == 0);
            state.begins
        };
        let Some(begins) = begins else {
            return Ok(None);
        };
        let mut chunks = pin!(self.piece(begins)?.read());
        let enough = match self.kind() {
            Kind::Picture => PICTURES_SEEN,
            Kind::Sound => SOUNDS_HEARD,
        };
        let mut samples = Vec::new();
        while samples.len() < enough
            && let Some(chunk) = chunks.next().await
        {
            let chunk = chunk?;
            let mut reader = Reader::new(&chunk[..]);
            while let Ok(Some(Part::Samples(more))) = reader.next().await {
                samples.extend(more);
            }
        }
        samples.truncate(enough);
        let Some(bytes) = self.cutter(None, 0).beginning(samples) else {
            return Ok(None);
        };
        let look = Arc::new(Piece::default());
        look.push(bytes);
        look.finish(Ok(()));
        // Whoever asks for it once more wants to see it.
        self.state().begins = None;
        Ok(Some(look))
    }

    fn start_run(self: &Arc<Self>, state: &mut State, first: usize) {
        state.end_run(&TrackError::Abandoned);
        self.begin_run(state, first, first);
    }

    /// Runs from piece `first` on, for a player that asked for `wanted`.
    fn begin_run(
        self: &Arc<Self>,
        state: &mut State,
        first: usize,
        wanted: usize,
    ) {
        // What was made for another part of the film only takes up memory.
        let grid = &self.setup.grid;
        let near = first.min(wanted).saturating_sub(KEPT_BEHIND)
            ..=grid.piece_at(grid.start_ms(first) + self.ahead_ms());
        // Someone may be waiting for a piece that is not done.
        state
            .pieces
            .retain(|n, piece| near.contains(n) || !piece.is_done());
        state.runs += 1;
        let number = state.runs;
        let (wanted, asked) = watch::channel(wanted);
        let Setup {
            stream,
            routes,
            features,
            ..
        } = &*self.setup;
        let busy = match &self.work {
            Work::EncodePicture {
                track,
                target,
                route,
            } => Some(routes.begin(*stream, features, route, track, target)),
            _ => None,
        };
        let track = Arc::clone(self);
        let task = tokio::spawn(async move {
            let result = track.make(number, first, asked).await;
            let result = track.explain(result).await;
            track.run_ended(number, result);
        });
        state.run = Some(Run {
            number,
            first,
            next: first,
            wanted,
            task: task.abort_handle(),
            busy,
            speed: None,
        });
    }

    /// A disk that is gone is not FFmpeg's fault, nor that of a graphics
    /// device.
    async fn explain(
        &self,
        result: Result<(), TrackError>,
    ) -> Result<(), TrackError> {
        let Err(TrackError::Stopped(_) | TrackError::Stalled) = &result else {
            return result;
        };
        match tokio::fs::File::open(&self.setup.film.path).await {
            Ok(_) => result,
            Err(error) => Err(TrackError::Unreadable(Arc::new(error))),
        }
    }

    fn run_ended(
        self: &Arc<Self>,
        number: u64,
        result: Result<(), TrackError>,
    ) {
        let mut state = self.state();
        let own = state.run.as_ref().filter(|run| run.number == number);
        let Some(run) = own else { return };
        let (first, next) = (run.first, run.next);
        let wanted = *run.wanted.borrow();
        let Setup {
            routes, film, grid, ..
        } = &*self.setup;
        let error = match result {
            Err(error) if next < grid.len() => error,
            // What FFmpeg says after the last piece no longer matters.
            _ => return state.end_run(&TrackError::NoSuchPiece),
        };
        tracing::warn!(%error, "a converted stream stopped");
        let stopped = matches!(
            error,
            TrackError::Start(_) | TrackError::Stopped(_) | TrackError::Stalled
        );
        if stopped && grid.start_ms(next) - grid.start_ms(first) >= PROVEN_MS {
            // Whoever reads the piece it was working on has to ask again.
            // The others need not know.
            let begun = |piece: &Arc<Piece>| piece.size() > 0;
            if state.pieces.get(&next).is_some_and(begun)
                && let Some(piece) = state.pieces.remove(&next)
            {
                piece.finish(Err(error));
            }
            return self.begin_run(&mut state, next, wanted);
        }
        if stopped && let Work::EncodePicture { route, .. } = &self.work {
            routes.failed(route, &film.path);
        }
        state.end_run(&error);
        state.failure = Some(error);
    }

    /// Ends its FFmpeg. The run itself keeps the track alive until then.
    pub(crate) fn stop(&self) {
        self.state().end_run(&TrackError::Abandoned);
    }

    /// Makes everything from piece `first` to the end of the film.
    async fn make(
        &self,
        number: u64,
        mut first: usize,
        mut asked: watch::Receiver<usize>,
    ) -> Result<(), TrackError> {
        let setup = &*self.setup;
        let words = self.words.get_or_init(|| self.find_words()).await;
        let facts = &setup.film.facts;
        let job = Job {
            tools: setup.routes.tools(),
            features: &setup.features,
            path: &setup.film.path,
            container: &facts.container,
            start: facts.start,
            keyframes: setup.keyframes.as_ref(),
            grid: &setup.grid,
            work: &self.work,
            words: words.as_deref(),
        };
        let mut tried = 0;
        // Where the picture is over, how much further back to look for the
        // last of it, in milliseconds.
        let mut back = 0;
        loop {
            let since = match words {
                Some(words) => since(words, setup.grid.start_ms(first)).await,
                None => None,
            };
            let places = job.places(first, since);
            // The last try has to do with what it finds.
            let slack = job.slack_ms(first);
            let slack = slack.filter(|_| tried + 1 < places.len());
            let place = places[tried];
            let end = self
                .convert(&job, number, first, place, slack, &mut asked)
                .await?;
            match end {
                End::Film => return Ok(()),
                End::Span(next) => (first, tried) = (next, 0),
                End::Missed => tried += 1,
                End::Over => {
                    let from = setup.grid.start_ms(first).saturating_sub(back);
                    let index = setup.keyframes.as_ref();
                    let key = index.and_then(|index| index.last_before(from));
                    let piece = setup.grid.piece_at(key.unwrap_or(from));
                    (first, tried) = (piece.min(first - 1), 0);
                    back = back * 5 + 10_000;
                }
            }
        }
    }

    /// The subtitles that belong into this picture. A film goes on without
    /// them where they cannot be read.
    async fn find_words(&self) -> Option<Arc<Pictures>> {
        let Work::EncodePicture { target, .. } = &self.work else {
            return None;
        };
        let choice = target.burn.clone()?;
        let film = Arc::clone(&self.setup.film);
        let open = move || {
            Pictures::open(&film.path, &film.facts, &film.files, &choice)
        };
        let found = spawn_blocking(open).await.map_err(io::Error::other);
        let found = found.and_then(|found| found);
        let found = found.inspect_err(|error| {
            tracing::warn!(film = %self.setup.film.path.display(), %error,
                "subtitles are not drawn");
        });
        found.ok().map(Arc::new)
    }

    /// Runs FFmpeg once, reading from `place`, for piece `first` and what
    /// follows. Its first picture may come `slack` milliseconds late.
    async fn convert(
        &self,
        job: &Job<'_>,
        number: u64,
        first: usize,
        place: f64,
        slack: Option<u64>,
        asked: &mut watch::Receiver<usize>,
    ) -> Result<End, TrackError> {
        let mut child = job
            .command(first, place)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|error| TrackError::Start(Arc::new(error)))?;
        // Ends with the child, which ends with this function.
        let complaints = tokio::spawn(read_tail(child.stderr.take()));
        let output = child.stdout.take().ok_or(TrackError::Abandoned)?;
        let mut reader =
            Reader::new(tokio::io::BufReader::with_capacity(256 << 10, output));
        let end = job.end(first);
        let mut cutter: Option<Cutter> = None;
        let mut cuts = Vec::new();
        let mut pace = Pace::default();
        let broken = loop {
            let part = tokio::time::timeout(PATIENCE, reader.next())
                .await
                .map_err(|_| TrackError::Stalled)?;
            match part {
                Ok(Some(Part::Head(head))) => {
                    cutter = Some(self.cutter(Some(&head), first));
                    self.set_head(head)?;
                }
                Ok(Some(Part::Samples(samples))) => {
                    let Some(cutter) = &mut cutter else { continue };
                    for sample in samples {
                        let Some(sample) = cutter.place(sample) else {
                            continue;
                        };
                        let late = cutter.late_ms().unwrap_or(0);
                        if slack.is_some_and(|slack| late > slack) {
                            return Ok(End::Missed);
                        }
                        let next = Some(&sample);
                        self.fill(number, cutter, next, &mut cuts, asked)
                            .await?;
                        cutter.push(sample, &mut cuts);
                        if cutter.piece() >= end {
                            self.deliver(number, &mut cuts)?;
                            return Ok(End::Span(cutter.piece()));
                        }
                    }
                    if cutter.is_past_end() {
                        cutter.finish(&mut cuts);
                        self.deliver(number, &mut cuts)?;
                        return Ok(End::Film);
                    }
                }
                Ok(None) => break None,
                Err(error) => break Some(error),
            }
            self.deliver(number, &mut cuts)?;
            let made = cutter.as_ref().and_then(Cutter::reached_ms);
            let now = Instant::now();
            let waited = self.wait_for_player(asked).await;
            if let Some(made) = made {
                self.judge(number, &mut pace, now, made, waited)?;
            }
        };
        let status = child
            .wait()
            .await
            .map_err(|error| TrackError::Start(Arc::new(error)))?;
        let complaints = complaints.await.unwrap_or_default();
        if let Some(FragmentError::Unexpected(what)) = broken {
            return Err(TrackError::Stopped(what.into()));
        }
        if !status.success() || broken.is_some() {
            return Err(TrackError::Stopped(complaint(&complaints)));
        }
        let begun = cutter.as_ref().is_some_and(|one| one.late_ms().is_some());
        if slack.is_some() && !begun {
            return Ok(End::Missed);
        }
        let mut cutter = match cutter {
            Some(cutter) => cutter,
            None if first == 0 => {
                return Err(TrackError::Stopped(NOTHING.into()));
            }
            None if self.work.is_picture() => return Ok(End::Over),
            None => self.cutter(None, first),
        };
        // This track may end before the film does.
        self.fill(number, &mut cutter, None, &mut cuts, asked)
            .await?;
        cutter.finish(&mut cuts);
        self.deliver(number, &mut cuts)?;
        Ok(End::Film)
    }

    /// Goes on up to `next`, or to the end of the film, where this track has
    /// nothing. Players of streams stop at a piece with nothing in it.
    async fn fill(
        &self,
        number: u64,
        cutter: &mut Cutter,
        next: Option<&Sample>,
        cuts: &mut Vec<Cut>,
        asked: &mut watch::Receiver<usize>,
    ) -> Result<(), TrackError> {
        if !cutter.misses(next) {
            return Ok(());
        }
        let tools = self.setup.routes.tools();
        let silence = self.silence.get_or_init(|| silence(tools, &self.work));
        let silence = silence.await.as_ref();
        while cutter.fill(next, silence, cuts) {
            self.deliver(number, cuts)?;
            self.wait_for_player(asked).await;
        }
        Ok(())
    }

    /// `head` is `None` for a run that found nothing.
    fn cutter(&self, head: Option<&Head>, first: usize) -> Cutter {
        let edges = self.setup.grid.edges().iter();
        let lead = match self.work {
            Work::CopyPicture { .. } => DECODE_LEAD_MS,
            _ => 0,
        };
        let cutter = Cutter::new(
            self.kind(),
            head.map_or([0; 4], |head| head.entry.0),
            head.map_or_else(|| self.time_scale(), |head| head.time_scale),
            edges.map(|edge| edge + HEAD_START_MS),
            first,
        )
        .with_lead(lead);
        if self.setup.one_variant {
            cutter.begun_early(EARLY_MS)
        } else {
            cutter
        }
    }

    /// Tells this track's head from any other. `None` until a player may have
    /// one.
    pub(crate) fn mark(&self) -> Option<u64> {
        self.head.borrow().as_ref().map(Head::mark).or(self.given)
    }

    fn set_head(&self, head: Head) -> Result<(), TrackError> {
        let mut fits = self.given.is_none_or(|given| given == head.mark());
        if !fits {
            return Err(TrackError::Changed);
        }
        self.head.send_if_modified(|current| match current {
            Some(current) => {
                fits = current.mark() == head.mark();
                false
            }
            None => {
                *current = Some(head);
                true
            }
        });
        if fits {
            Ok(())
        } else {
            Err(TrackError::Changed)
        }
    }

    /// Hands finished parts to whoever waits for them.
    fn deliver(
        &self,
        number: u64,
        cuts: &mut Vec<Cut>,
    ) -> Result<(), TrackError> {
        if cuts.is_empty() {
            return Ok(());
        }
        let mut state = self.state();
        let state = &mut *state;
        let Some(run) = state.run.as_mut().filter(|run| run.number == number)
        else {
            return Err(TrackError::Abandoned);
        };
        for cut in cuts.drain(..) {
            match cut {
                Cut::Chunk(n, bytes) => {
                    let piece = state.pieces.entry(n).or_default();
                    // An earlier run may have made it already.
                    if !piece.is_done() {
                        piece.push(bytes);
                    }
                }
                Cut::End(n) => {
                    let piece = state.pieces.entry(n).or_default();
                    if piece.size() == 0 {
                        piece.push(self.empty(n));
                    }
                    piece.finish(Ok(()));
                    // A run may have had to go back.
                    run.next = run.next.max(n + 1);
                    state.failure = None;
                }
            }
        }
        let wanted = *run.wanted.borrow();
        state
            .pieces
            .retain(|n, piece| *n + KEPT_BEHIND >= wanted || !piece.is_done());
        Ok(())
    }

    fn time_scale(&self) -> u32 {
        let head = self.head.borrow();
        head.as_ref()
            .map_or(self.work.time_scale(), |head| head.time_scale)
    }

    fn empty(&self, n: usize) -> Bytes {
        let start = self.setup.grid.start_ms(n) + HEAD_START_MS;
        Cutter::empty(self.time_scale(), start, n, self.kind())
    }

    /// Returns once the player is close enough for more to be useful.
    /// Meanwhile FFmpeg waits for its pipe to be read. Whether it had to.
    async fn wait_for_player(
        &self,
        asked: &mut watch::Receiver<usize>,
    ) -> bool {
        let mut waited = false;
        loop {
            let wanted = *asked.borrow_and_update();
            if !self.is_far_ahead(wanted) || asked.changed().await.is_err() {
                return waited;
            }
            waited = true;
        }
    }

    /// Ends a run that makes film more slowly than it is watched, if the
    /// player has to wait for it and the machine could do better. The film was
    /// made up to `made_ms` by `now`, and then the run may have `waited`.
    fn judge(
        &self,
        number: u64,
        pace: &mut Pace,
        now: Instant,
        made_ms: u64,
        waited: bool,
    ) -> Result<(), TrackError> {
        let Work::EncodePicture { track, target, .. } = &self.work else {
            return Ok(());
        };
        let (since, _) = *pace.since.get_or_insert((now, made_ms));
        if !waited && now - since < JUDGED_OVER {
            return Ok(());
        }
        let speed = pace.count(now, made_ms);
        let slow = !waited && speed < 1.0;
        pace.slow = if slow { pace.slow + 1 } else { 0 };
        let mut state = self.state();
        let own = state.run.as_mut().filter(|run| run.number == number);
        let Some(run) = own else { return Ok(()) };
        run.speed = pace.speed();
        if pace.slow < 2 {
            return Ok(());
        }
        let waits = run.next <= *run.wanted.borrow() + 1;
        let Setup { features, film, .. } = &*self.setup;
        let better = run.busy.as_ref().is_some_and(|busy| {
            busy.fell_behind(speed, features, &film.path, track, target)
        });
        if waits && better {
            return Err(TrackError::TooSlow);
        }
        Ok(())
    }

    fn is_far_ahead(&self, wanted: usize) -> bool {
        let state = self.state();
        let Some(run) = &state.run else { return false };
        // The piece being asked for and the one after it are always made.
        if run.next < wanted + 2 {
            return false;
        }
        let grid = &self.setup.grid;
        let film = grid.start_ms(run.next) - grid.start_ms(wanted + 1);
        let media = state.pieces.range(wanted + 1..).map(|(_, one)| one.size());
        film >= self.ahead_ms() || media.sum::<usize>() >= AHEAD_BYTES
    }

    /// Stops a run nobody has asked anything of for a while, and forgets its
    /// pieces a little later. Whether anything is left.
    pub(crate) fn rest(&self, stop: Duration, forget: Duration) -> bool {
        let mut state = self.state();
        let idle = state.used.elapsed();
        if idle >= stop {
            state.end_run(&TrackError::Abandoned);
        }
        if idle >= forget {
            state.pieces.clear();
        }
        state.run.is_some() || !state.pieces.is_empty()
    }

    /// Why the last run ended, unless something was made since.
    pub(crate) fn failure(&self) -> Option<TrackError> {
        self.state().failure.clone()
    }

    /// How many times faster than the film it is being made, if it is.
    pub(crate) fn speed(&self) -> Option<f64> {
        self.state().run.as_ref()?.speed
    }

    pub(crate) fn work(&self) -> &Work {
        &self.work
    }
}

/// Since when the words have been on the screen that are there at `ms`.
async fn since(words: &Arc<Pictures>, ms: u64) -> Option<u64> {
    let words = Arc::clone(words);
    let since = spawn_blocking(move || words.since(ms)).await;
    since.ok()?.ok()?
}

/// A piece of a track. It can be read while it is still being made.
#[derive(Debug, Default)]
pub struct Piece {
    content: watch::Sender<Content>,
    /// Bytes that have left for a player.
    sent: AtomicUsize,
}

#[derive(Debug, Default)]
struct Content {
    chunks: Vec<Bytes>,
    end: Option<Result<(), TrackError>>,
}

impl Content {
    fn size(&self) -> usize {
        self.chunks.iter().map(Bytes::len).sum()
    }
}

impl Piece {
    fn push(&self, bytes: Bytes) {
        self.content
            .send_modify(|content| content.chunks.push(bytes));
    }

    fn finish(&self, result: Result<(), TrackError>) {
        self.content.send_modify(|content| {
            content.end.get_or_insert(result);
        });
    }

    fn is_done(&self) -> bool {
        self.content.borrow().end.is_some()
    }

    fn size(&self) -> usize {
        self.content.borrow().size()
    }

    /// Whether a player can have got what comes before byte `first` from this
    /// piece. Another run may have encoded the same pictures in other bytes,
    /// and the rest of this piece would not fit those.
    pub fn has_sent(&self, first: usize) -> bool {
        first <= self.sent.load(Ordering::Relaxed)
    }

    /// Its size, once nothing will be added.
    pub fn final_size(&self) -> Option<usize> {
        // Borrowing it twice could wait for a writer that waits for this.
        let content = self.content.borrow();
        matches!(content.end, Some(Ok(()))).then(|| content.size())
    }

    /// The media from the start, as it becomes available.
    pub fn read(
        self: Arc<Self>,
    ) -> impl Stream<Item = Result<Bytes, TrackError>> + Send + 'static {
        let content = self.content.subscribe();
        stream::unfold(Some((self, content, 0, 0)), |reading| async move {
            let (piece, mut content, read, sent) = reading?;
            let next = {
                let ready = content
                    .wait_for(|content| {
                        content.chunks.len() > read || content.end.is_some()
                    })
                    .await
                    .ok()?;
                match (ready.chunks.get(read), &ready.end) {
                    (Some(bytes), _) => Ok(bytes.clone()),
                    (None, Some(Err(error))) => Err(error.clone()),
                    (None, _) => return None,
                }
            };
            let sent = sent + next.as_ref().map_or(0, Bytes::len);
            piece.sent.fetch_max(sent, Ordering::Relaxed);
            let more = next.is_ok().then_some((piece, content, read + 1, sent));
            Some((next, more))
        })
    }

    /// All of it, once it is complete.
    pub async fn whole(self: Arc<Self>) -> Result<Vec<Bytes>, TrackError> {
        let mut content = self.content.subscribe();
        let done = content
            .wait_for(|content| content.end.is_some())
            .await
            .map_err(|_| TrackError::Abandoned)?;
        match &done.end {
            Some(Err(error)) => Err(error.clone()),
            _ => {
                self.sent.fetch_max(done.size(), Ordering::Relaxed);
                Ok(done.chunks.clone())
            }
        }
    }
}
