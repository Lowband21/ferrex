//! The ways this machine can convert a picture.
//!
//! What a graphics driver claims and what it does are two things, so a device
//! is only used for what it did right in a trial (see [`trial`]). A route that
//! fails later is left out for a while, and the next best one takes over. One
//! that turns out slower than its trial is given less to do.

pub(crate) mod burn;
pub(crate) mod colours;
pub mod devices;
mod graphics;
mod report;
mod software;
mod survey;
mod trial;

pub use graphics::{Colours, Graphics};
pub use survey::{Attempt, Examined, Outcome, Subject, Survey};
pub use trial::Task;

use crate::{
    plan::{Converter, VideoCodec, VideoTarget, inside},
    tools::{Features, ToolError, Tools},
};
use ferrex_model::playback::{
    conversion::ConversionLimits,
    facts::{Transfer, VideoTrack},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::{OnceCell, OwnedSemaphorePermit, Semaphore};

/// One way of converting a picture, on one device.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// The processor, with x264 and x265.
    Software,
    Graphics(Graphics),
}

/// FFmpeg's arguments for converting a picture.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Recipe {
    /// Before the input: which device to open and how to decode.
    pub input: Vec<String>,
    /// To the size and colours of the target. If subtitles are to be drawn,
    /// the picture is then in the server's memory.
    pub filter: String,
    /// What is left to do for the encoder once they have been.
    pub last: Option<String>,
    /// The encoder and its settings.
    pub output: Vec<String>,
}

impl Route {
    pub(crate) fn makes(
        &self,
        features: &Features,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> bool {
        match self {
            Self::Software => software::makes(features, source, target),
            Self::Graphics(one) => one.makes(features, source, target),
        }
    }

    pub(crate) fn recipe(
        &self,
        features: &Features,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> Recipe {
        match self {
            Self::Software => software::recipe(features, source, target),
            Self::Graphics(one) => one.recipe(features, source, target),
        }
    }
}

/// Whether colours change, rather than only size and codec: from HDR to SDR,
/// or from Dolby Vision's own colours to any others.
fn recolours(source: &VideoTrack, target: &VideoTarget) -> bool {
    source.needs_dolby_vision()
        || source.is_hdr() && target.transfer == Transfer::Sdr
}

/// A route and what it showed in its trial.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Unit {
    pub route: Route,
    /// How many times faster than the film it did each task. Tasks it failed
    /// are missing.
    pub speeds: BTreeMap<Task, f64>,
}

impl Unit {
    /// The share of the device that a conversion keeps busy. `None` when it
    /// cannot do it at all.
    fn cost(
        &self,
        features: &Features,
        processor: Processor,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> Option<f64> {
        if !self.route.makes(features, source, target) {
            return None;
        }
        let wanted = Pixels::of(source, target);
        let encoding = match (target.codec, target.bit_depth) {
            (VideoCodec::H264, _) => Task::H264,
            (VideoCodec::Hevc, 8) => Task::Hevc,
            (VideoCodec::Hevc, _) => Task::Hdr,
        };
        let mut share = self.share(features, processor, encoding, wanted)?;
        if let Route::Graphics(device) = &self.route {
            // What its trials did not show.
            share += wanted.pictures * device.delay(source);
            let threads = device.leaves(features, source, wanted);
            share = share.max(threads / processor.able);
            if device.hands_over(source, target) {
                share = share.max(wanted.written / processor.between());
            }
        }
        Some(share)
    }

    /// The same for a picture of so much work that is encoded as in
    /// `encoding`, as far as trials show it.
    fn share(
        &self,
        features: &Features,
        processor: Processor,
        encoding: Task,
        wanted: Pixels,
    ) -> Option<f64> {
        if self.route == Route::Software {
            let threads_for = |pixels| software::threads(features, pixels);
            let task = if wanted.recolours {
                Task::Sdr
            } else {
                Task::H264
            };
            return Some(match self.speeds.get(&task) {
                Some(speed) => {
                    threads_for(wanted) / threads_for(task.pixels()) / speed
                }
                None => threads_for(wanted) / processor.threads as f64,
            });
        }
        // Decoder, filters and encoder work side by side; the slowest decides.
        let writes = encoding.pixels().written * self.speeds.get(&encoding)?;
        let mut most =
            (wanted.read / self.reads()).max(wanted.written / writes);
        let mut filters = Vec::new();
        if wanted.recolours {
            filters.push(Task::Sdr);
        }
        if wanted.interlaced {
            filters.push(Task::Interlaced);
        }
        for task in filters {
            let tried = task.pixels();
            let work =
                (wanted.read / tried.read).max(wanted.written / tried.written);
            most = most.max(work / self.speeds.get(&task)?);
        }
        // Real films have grain and movement, which trials lack.
        const HARDER: f64 = 1.25;
        most *= HARDER;
        if wanted.drawn {
            most = most.max(wanted.written / processor.between());
        }
        Some(most)
    }

    /// Millions of pixels a second that a graphics device reads at least.
    /// Trials in HD mostly show how fast its encoder is, and those in 4K more
    /// of its decoder.
    fn reads(&self) -> f64 {
        let speeds = self.speeds.iter();
        let shown = speeds.map(|(task, speed)| task.pixels().read * speed);
        shown.fold(0.0, f64::max)
    }
}

/// The processor, as the helper of a graphics device.
#[derive(Debug, Clone, Copy)]
struct Processor {
    threads: usize,
    /// How many threads it is worth at least, as [`software::threads`] counts
    /// them.
    able: f64,
}

impl Processor {
    /// Its own trials show how fast it is.
    fn of<'a>(
        mut units: impl Iterator<Item = &'a Unit>,
        features: &Features,
        threads: usize,
    ) -> Self {
        let tried = units.find(|unit| unit.route == Route::Software);
        let speeds = tried.into_iter().flat_map(|unit| &unit.speeds);
        let shown = speeds.map(|(task, speed)| {
            software::threads(features, task.pixels()) * speed
        });
        Self {
            threads,
            able: shown.reduce(f64::max).unwrap_or(threads as f64),
        }
    }

    /// Millions of pixels a second that it can change on their way between two
    /// parts of the device. One thread does most of that, and a machine with
    /// many has faster ones.
    fn between(self) -> f64 {
        let usual = (self.threads as f64 * 16.0).min(250.0);
        usual.max(self.able * 10.0)
    }
}

/// What makes one conversion more work than another.
#[derive(Debug, Clone, Copy)]
struct Pixels {
    /// Millions a second.
    read: f64,
    written: f64,
    /// Whole pictures written a second.
    pictures: f64,
    /// Read from AV1.
    av1: bool,
    codec: VideoCodec,
    recolours: bool,
    interlaced: bool,
    /// Subtitles are drawn into it.
    drawn: bool,
    /// Nothing but flat colours.
    plain: bool,
}

impl Pixels {
    fn of(source: &VideoTrack, target: &VideoTarget) -> Self {
        let rate = source.frames_per_second().unwrap_or(25.0);
        let kept = target.frame_rate.map_or(rate, |one| one.value().min(rate));
        let million = |width: u32, height: u32| {
            f64::from(width) * f64::from(height) / 1e6
        };
        Self {
            read: million(source.width, source.height) * rate,
            written: million(target.width, target.height) * kept,
            pictures: kept,
            av1: source.codec == "av1",
            codec: target.codec,
            recolours: recolours(source, target),
            interlaced: source.interlaced,
            drawn: target.burn.is_some(),
            plain: false,
        }
    }
}

/// Every working route of this machine, shared by all conversions.
#[derive(Debug, Clone)]
pub struct Routes(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    tools: Tools,
    features: OnceCell<Arc<Features>>,
    /// Background media comparisons have no playback stream or encoder.
    alignment: Arc<Semaphore>,
    /// Processor threads.
    threads: usize,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// The best first.
    units: Vec<Unit>,
    /// Why nothing can be converted at all.
    trouble: Option<String>,
    survey: Option<Arc<Survey>>,
    /// The hardware is being tried.
    testing: bool,
    limits: ConversionLimits,
    busy: HashMap<u64, Running>,
    next: u64,
    failures: Vec<Failure>,
    strains: HashMap<Route, Strain>,
}

/// A conversion under way.
#[derive(Debug)]
struct Running {
    /// The stream it is for. A player that changes to another quality has two
    /// of them running for a moment.
    stream: u64,
    story: bool,
    route: Route,
    /// The share of the device that it keeps busy.
    share: f64,
}

/// How many streams these conversions are for.
fn streams<'a>(running: impl Iterator<Item = &'a Running>) -> usize {
    running.map(|one| one.stream).collect::<HashSet<_>>().len()
}

impl State {
    fn share(
        &self,
        threads: usize,
        features: &Features,
        route: &Route,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> f64 {
        let mut units = self.units.iter();
        let processor = Processor::of(units.clone(), features, threads);
        let unit = units.find(|unit| unit.route == *route);
        let cost = unit
            .and_then(|unit| unit.cost(features, processor, source, target));
        cost.unwrap_or(1.0) * self.strain(route)
    }

    /// Whether a route failed with several films lately.
    fn rests(&self, route: &Route) -> bool {
        let recent = self.failures.iter().filter(|one| {
            one.route == *route && one.at.elapsed() < ROUTE_RESTS_FOR
        });
        let films = recent.map(|one| &one.path).collect::<HashSet<_>>();
        films.len() > 1 && *route != Route::Software
    }

    /// How many times longer than expected work takes on a route.
    fn strain(&self, route: &Route) -> f64 {
        let strain = self.strains.get(route);
        let strain = strain.filter(|one| one.seen.elapsed() < STRAIN_LASTS);
        strain.map_or(1.0, |one| one.times)
    }
}

#[derive(Debug)]
struct Failure {
    route: Route,
    path: PathBuf,
    at: Instant,
}

/// What conversions taught about a route that its trial had not.
#[derive(Debug)]
struct Strain {
    times: f64,
    seen: Instant,
}

/// Something else may have kept the machine busy.
const STRAIN_LASTS: Duration = Duration::from_secs(3600);

/// A route that failed with a film is not tried with it again for this long.
const FILM_AVOIDS_FOR: Duration = Duration::from_secs(3600);
/// One that failed with several films in this time is not used for any.
const ROUTE_RESTS_FOR: Duration = Duration::from_secs(600);

/// How much of a device all its conversions together may keep busy. The rest
/// lets a viewer's stream get ahead after a seek.
const FULL: f64 = 0.8;

/// How busy a film may keep a device with nothing else to do, if it would
/// otherwise be refused. It gets ahead more slowly then. Real films need less
/// than the estimate as a rule, and a device that falls behind is found out.
const ALONE: f64 = 1.1;

impl Routes {
    /// Starts with the processor alone. [`Self::explore`] finds the rest.
    pub fn new(tools: Tools) -> Self {
        let units = vec![Unit {
            route: Route::Software,
            speeds: BTreeMap::new(),
        }];
        Self(Arc::new(Inner {
            tools,
            features: OnceCell::new(),
            alignment: Arc::new(Semaphore::new(1)),
            threads: std::thread::available_parallelism()
                .map_or(1, usize::from),
            state: Mutex::new(State {
                units,
                ..State::default()
            }),
        }))
    }

    pub fn tools(&self) -> &Tools {
        &self.0.tools
    }

    pub(crate) fn begin_alignment(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.0.alignment).try_acquire_owned().ok()
    }

    /// What the installed FFmpeg can do.
    pub async fn features(&self) -> Result<Arc<Features>, ToolError> {
        let read = || async { self.0.tools.features().await.map(Arc::new) };
        let features = self.0.features.get_or_try_init(read).await.cloned();
        let trouble = features.as_ref().err().map(report::trouble);
        self.state().trouble = trouble;
        features
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was found out about this machine, once it has been.
    pub fn survey(&self) -> Option<Arc<Survey>> {
        self.state().survey.clone()
    }

    /// How many pictures are being converted now, each for one stream.
    pub fn conversions(&self) -> usize {
        streams(self.state().busy.values())
    }

    pub fn limits(&self) -> ConversionLimits {
        self.state().limits
    }

    /// For films that are opened from now on.
    pub fn limit(&self, limits: ConversionLimits) {
        self.state().limits = limits;
    }

    /// A number for a new stream.
    pub(crate) fn stream(&self) -> u64 {
        let mut state = self.state();
        state.next += 1;
        state.next
    }

    /// What this machine can do for `path` right now.
    pub async fn now(&self, path: &Path) -> Now {
        self.now_without(None, path).await
    }

    /// The same, once the stream with the number `ended` has made room.
    pub async fn now_without(&self, ended: Option<u64>, path: &Path) -> Now {
        let features = self.features().await;
        if let Err(error) = &features {
            tracing::error!(%error, "nothing can be converted");
        }
        let ends = |_, one: &Running| Some(one.stream) == ended;
        self.standing(features.ok(), path, &ends)
    }

    /// What this machine could do for `path` if some conversions, each given
    /// with its number, made room.
    fn standing(
        &self,
        features: Option<Arc<Features>>,
        path: &Path,
        ends: &dyn Fn(u64, &Running) -> bool,
    ) -> Now {
        let mut state = self.state();
        state
            .failures
            .retain(|one| one.at.elapsed() < FILM_AVOIDS_FOR);
        let good = |unit: &&Unit| {
            let mut failures = state.failures.iter();
            let fails =
                failures.any(|one| one.route == unit.route && one.path == path);
            !fails && !state.rests(&unit.route)
        };
        let (mut units, others) =
            state.units.iter().partition::<Vec<_>, _>(good);
        // Without the processor, nothing might be left to try.
        let last = others.into_iter();
        units.extend(last.filter(|unit| unit.route == Route::Software));
        let others = || {
            let all = state.busy.iter();
            all.filter(|(number, one)| !ends(**number, one))
                .map(|(_, one)| one)
        };
        let units = units.into_iter().map(|unit| {
            let same = others().filter(|one| one.route == unit.route);
            Standing {
                unit: unit.clone(),
                busy: same.map(|one| one.share).sum(),
                strain: state.strain(&unit.route),
            }
        });
        Now {
            features,
            units: units.collect(),
            others: streams(others()),
            limits: state.limits,
            routes: self.clone(),
        }
    }

    /// Notes that a route could not go on with a film.
    pub(crate) fn failed(&self, route: &Route, path: &Path) {
        self.state().failures.push(Failure {
            route: route.clone(),
            path: path.to_owned(),
            at: Instant::now(),
        });
    }

    /// Counts a conversion for a stream until the answer is dropped.
    pub(crate) fn begin(
        &self,
        stream: u64,
        features: &Features,
        route: &Route,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> Busy {
        let mut state = self.state();
        let share =
            state.share(self.0.threads, features, route, source, target);
        let number = state.next;
        state.next += 1;
        let route = route.clone();
        let running = Running {
            stream,
            story: false,
            route,
            share,
        };
        state.busy.insert(number, running);
        Busy {
            routes: self.clone(),
            number,
        }
    }

    /// A short edit occupies one software encoder, even when many files
    /// contribute to it. Take the slot before probing any of them. Publishing
    /// it under the same lock as admission keeps two edits from racing for
    /// the last place, and lets the ordinary planner see the work.
    pub(crate) fn begin_story(&self) -> Option<Busy> {
        let mut state = self.state();
        if !state.limits.convert
            || state.busy.values().any(|one| one.story)
            || state
                .limits
                .at_once
                .is_some_and(|n| streams(state.busy.values()) >= n as usize)
        {
            return None;
        }
        let number = state.next;
        state.next += 1;
        // Like stream(), use the incremented value. The previous number
        // may already identify a player still preparing its first frame.
        let stream = state.next;
        state.busy.insert(
            number,
            Running {
                stream,
                story: true,
                route: Route::Software,
                // The admission still counts toward the owner's limit.
                // No decoder has started while we resolve the inputs.
                share: 0.0,
            },
        );
        Some(Busy {
            routes: self.clone(),
            number,
        })
    }
}

/// A share of a device that is in use.
#[derive(Debug)]
pub(crate) struct Busy {
    routes: Routes,
    number: u64,
}

impl Busy {
    /// Each part can be a different quality and codec. Charge the measured
    /// load for that part instead of excluding *every* software transcode,
    /// even on a machine with plenty of spare capacity.
    pub(crate) fn story_part(
        &self,
        features: &Features,
        source: &VideoTrack,
        target: &VideoTarget,
    ) {
        let mut state = self.routes.state();
        let share = state.share(
            self.routes.0.threads,
            features,
            &Route::Software,
            source,
            target,
        );
        if let Some(own) =
            state.busy.get_mut(&self.number).filter(|one| one.story)
        {
            own.share = share;
        }
    }

    /// Learns that a conversion runs at only `speed` times the film's own.
    /// Whether the machine could do this film in time in some other way.
    pub(crate) fn fell_behind(
        &self,
        speed: f64,
        features: &Arc<Features>,
        path: &Path,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> bool {
        self.learn(speed.max(0.05));
        let features = Some(Arc::clone(features));
        let own = |number, _: &Running| number == self.number;
        let now = self.routes.standing(features, path, &own);
        now.in_time(source, target).is_some()
    }

    fn learn(&self, speed: f64) {
        let mut state = self.routes.state();
        let state = &mut *state;
        let Some(own) = state.busy.get(&self.number) else {
            return;
        };
        let route = own.route.clone();
        let shares = state.busy.values_mut().filter(|one| one.route == route);
        let mut shares = shares.map(|one| &mut one.share).collect::<Vec<_>>();
        let expected = shares.iter().map(|share| **share).sum::<f64>();
        let more = 1.0 / speed / expected;
        if more <= 1.0 {
            return;
        }
        for share in &mut shares {
            **share *= more;
        }
        let times = state.strain(&route) * more;
        tracing::warn!(
            ?route,
            speed,
            times,
            "converting takes longer than expected"
        );
        let seen = Instant::now();
        state.strains.insert(route, Strain { times, seen });
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.routes.state().busy.remove(&self.number);
    }
}

/// What a machine could do for one film at one moment.
#[derive(Debug, Clone)]
pub struct Now {
    pub(crate) routes: Routes,
    /// `None` when FFmpeg does not run.
    pub(crate) features: Option<Arc<Features>>,
    units: Vec<Standing>,
    /// Streams whose picture is converted.
    others: usize,
    limits: ConversionLimits,
}

/// A route at one moment.
#[derive(Debug, Clone)]
struct Standing {
    unit: Unit,
    /// The share of it that is in use.
    busy: f64,
    strain: f64,
}

impl Standing {
    /// Nothing runs on it, and nothing took longer than expected.
    fn is_free(&self) -> bool {
        self.busy <= 0.0 && self.strain <= 1.0
    }
}

/// Sizes to settle for when a machine is too slow for what is wanted.
const SMALLER: [(u32, u32); 3] = [(1920, 1080), (1280, 720), (854, 480)];

/// `wanted` and the smaller ones, the largest first.
fn sizes(wanted: &VideoTarget) -> impl Iterator<Item = VideoTarget> + '_ {
    let smaller = SMALLER.into_iter();
    let smaller =
        smaller.map(move |size| wanted.shrunk(inside(wanted.size(), size)));
    std::iter::once(wanted.clone()).chain(smaller)
}

impl Now {
    /// The same machine with nothing else to do.
    pub fn idle(mut self) -> Self {
        for one in &mut self.units {
            (one.busy, one.strain) = (0.0, 1.0);
        }
        self.others = 0;
        self
    }

    /// The same machine for a film that plays already. That goes on, even if
    /// the owner has turned converting off since. It may get smaller.
    pub fn going_on(mut self) -> Self {
        self.limits = ConversionLimits {
            largest: self.limits.largest,
            ..ConversionLimits::default()
        };
        self
    }

    /// The best route that keeps up with `target`, and otherwise the one
    /// that comes closest.
    pub fn choose(
        &self,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> Option<Route> {
        let costs = self.costs(source, target).collect::<Vec<_>>();
        let first = costs.iter().find(|(_, load)| *load <= FULL);
        let alone = costs
            .iter()
            .filter(|(one, load)| one.is_free() && *load <= ALONE);
        let least = |a: &&(_, f64), b: &&(_, f64)| a.1.total_cmp(&b.1);
        let chosen = first
            .or_else(|| alone.min_by(least))
            .or_else(|| costs.iter().min_by(least));
        chosen.map(|(one, _)| one.unit.route.clone())
    }

    /// Routes that can make `target`, and how busy each would then be.
    fn costs(
        &self,
        source: &VideoTrack,
        target: &VideoTarget,
    ) -> impl Iterator<Item = (&Standing, f64)> {
        let units = self.units.iter().map(|one| &one.unit);
        let threads = self.routes.0.threads;
        let known = self.features.as_deref();
        let known = known.map(|features| {
            (features, Processor::of(units, features, threads))
        });
        self.units.iter().filter_map(move |one| {
            let (features, processor) = known?;
            let cost = one.unit.cost(features, processor, source, target)?;
            Some((one, one.busy + cost * one.strain))
        })
    }

    /// `wanted`, or the largest smaller picture that can be made in time.
    fn in_time(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        sizes(wanted).find(|target| {
            self.costs(source, target).any(|(_, load)| load <= FULL)
        })
    }

    /// The least demanding picture, if something that has nothing else to do
    /// can make it, with little time to spare.
    fn just_in_time(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        let load = |target: &VideoTarget| {
            let costs = self.costs(source, target);
            let free = costs.filter(|(one, _)| one.is_free());
            free.map(|(_, load)| load).min_by(f64::total_cmp)
        };
        let all = sizes(wanted).filter_map(|one| Some((load(&one)?, one)));
        let (load, least) = all.min_by(|a, b| a.0.total_cmp(&b.0))?;
        (load <= ALONE).then_some(least)
    }
}

impl Converter for Now {
    fn works(&self) -> bool {
        self.features.is_some() && self.limits.convert
    }

    fn largest(&self) -> (u32, u32) {
        let limits = self.limits.largest.limits();
        limits.map_or((u32::MAX, u32::MAX), |one| (one.width, one.height))
    }

    fn draws(&self) -> bool {
        self.works()
    }

    fn convert(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        let most = self.limits.at_once.map_or(usize::MAX, |most| most as usize);
        if self.others >= most {
            return None;
        }
        let smallest = || {
            // One bad hour is no reason to refuse a film.
            let mut rested = self.clone();
            rested.units.iter_mut().for_each(|one| one.strain = 1.0);
            rested.in_time(source, wanted)?;
            let [.., size] = SMALLER;
            Some(wanted.shrunk(inside(wanted.size(), size)))
        };
        self.in_time(source, wanted)
            .or_else(|| self.just_in_time(source, wanted))
            .or_else(smallest)
    }

    fn convert_alone(
        &self,
        source: &VideoTrack,
        wanted: &VideoTarget,
    ) -> Option<VideoTarget> {
        self.clone().idle().convert(source, wanted)
    }
}

/// Settings that Jellyfin's tone-mapping filters have in common.
fn curve(target: &VideoTarget) -> &'static str {
    if target.transfer == Transfer::Sdr {
        "p=bt709:t=bt709:m=bt709:tonemap=bt2390:peak=100:desat=0"
    } else {
        "p=bt2020:t=smpte2084:m=bt2020:tonemap=none"
    }
}

/// Arguments from words, for the parts that never change.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split_whitespace().map(String::from)
}

/// Bits per second an encoder aims at and may reach for a moment.
fn rate(target: &VideoTarget) -> impl Iterator<Item = String> {
    ["-b:v", "-maxrate", "-bufsize"]
        .into_iter()
        .zip([target.bit_rate, target.peak_rate(), target.buffer()])
        .flat_map(|(name, bits)| [name.to_owned(), bits.to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use devices::Device;
    use ferrex_model::playback::{
        facts::{DolbyVision, Ratio},
        plan::Quality,
    };

    /// What a common build of FFmpeg has.
    const COMMON: &str = "libx264 libx265 zscale tonemap";
    /// And the build that Ferrex's packages bring.
    const PACKAGED: &str = "libx264 libx265 tonemapx";
    const TESTED: [(Task, f64); 5] = [
        (Task::H264, 8.0),
        (Task::Hevc, 6.0),
        (Task::Hdr, 2.0),
        (Task::Sdr, 3.0),
        (Task::Interlaced, 6.0),
    ];

    fn routes(threads: usize, units: Vec<Unit>) -> Routes {
        routes_with(COMMON, threads, units)
    }

    fn routes_with(features: &str, threads: usize, units: Vec<Unit>) -> Routes {
        Routes(Arc::new(Inner {
            tools: Tools::new("ffmpeg", "ffprobe"),
            features: OnceCell::from(Arc::new(Features::of(features))),
            alignment: Arc::new(Semaphore::new(1)),
            threads,
            state: Mutex::new(State {
                units,
                ..State::default()
            }),
        }))
    }

    fn processor() -> Unit {
        Unit {
            route: Route::Software,
            speeds: BTreeMap::new(),
        }
    }

    fn graphics(number: u32, speeds: &[(Task, f64)]) -> Unit {
        let graphics = Graphics {
            device: Device::Nvidia(number),
            low_power: false,
            colours: Colours::Device,
            deinterlaces: true,
            av1: false,
        };
        Unit {
            route: Route::Graphics(graphics),
            speeds: speeds.iter().copied().collect(),
        }
    }

    fn film(codec: &str, width: u32, transfer: &str) -> VideoTrack {
        serde_json::from_value(serde_json::json!({
            "index": 0, "codec": codec, "width": width, "height": width * 9 / 16,
            "bit_depth": 10, "chroma": "4:2:0", "pixel_format": "yuv420p10le",
            "transfer": transfer, "frame_rate": [24000, 1001],
        }))
        .unwrap()
    }

    /// In 4K and HDR, with so many pictures a second.
    fn fast(codec: &str, rate: u32) -> VideoTrack {
        VideoTrack {
            frame_rate: Some(Ratio(rate, 1)),
            ..film(codec, 3840, "pq")
        }
    }

    fn target(
        codec: VideoCodec,
        width: u32,
        transfer: Transfer,
    ) -> VideoTarget {
        VideoTarget {
            codec,
            width,
            height: width * 9 / 16,
            transfer,
            bit_depth: if transfer == Transfer::Sdr { 8 } else { 10 },
            frame_rate: None,
            bit_rate: 12_000_000,
            steady: false,
            burn: None,
        }
    }

    #[test]
    fn no_decoder_has_to_hold_more_than_its_level_promises() {
        // From the tables of both standards, for High profile and Main tier.
        for (codec, width, bit_rate, level, holds) in [
            (VideoCodec::H264, 1920, 10_000_000, 40, 31_250_000),
            (VideoCodec::Hevc, 1280, 5_000_000, 93, 10_000_000),
            (VideoCodec::Hevc, 1920, 10_000_000, 123, 20_000_000),
            (VideoCodec::Hevc, 3840, 25_000_000, 153, 40_000_000),
        ] {
            let target = VideoTarget {
                bit_rate,
                ..target(codec, width, Transfer::Sdr)
            };
            assert_eq!(target.level(), level, "{target:?}");
            let room = target.peak_rate()..=holds;
            assert!(room.contains(&target.buffer()), "{target:?}");
        }
    }

    #[tokio::test]
    async fn a_slow_machine_settles_for_a_smaller_picture() {
        let wanted = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let cases = [
            (8, film("hevc", 1920, "sdr"), Some(1080)),
            (4, film("hevc", 1920, "sdr"), Some(720)),
            (32, film("hevc", 3840, "pq"), Some(1080)),
            (16, film("hevc", 3840, "pq"), Some(720)),
            (2, film("hevc", 3840, "pq"), None),
        ];
        for (threads, film, height) in cases {
            let now = routes(threads, vec![processor()]);
            let now = now.now(Path::new("film")).await;
            let made = now.convert(&film, &wanted).map(|one| one.height);
            assert_eq!(made, height, "{threads} threads, {}", film.width);
        }
    }

    #[tokio::test]
    async fn trials_in_4k_show_how_fast_a_device_reads() {
        // Of Intel's UHD 630 and of a small AMD device.
        let intel = [14.8, 5.6, 1.3, 6.7, 13.6];
        let amd = [7.4, 11.3, 2.7, 3.1, 7.3];
        let to_sdr = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let to_hdr = target(VideoCodec::Hevc, 1920, Transfer::Pq);
        for (speeds, codec, rate, wanted, manages) in [
            (intel, "hevc", 60, &to_sdr, true),
            (intel, "hevc", 60, &to_hdr, true),
            (intel, "hevc", 240, &to_sdr, false),
            (amd, "hevc", 60, &to_sdr, true),
            (amd, "h264", 60, &to_sdr, true),
            (amd, "hevc", 120, &to_sdr, false),
        ] {
            let tasks = TESTED.iter().map(|one| one.0).zip(speeds);
            let unit = graphics(0, &tasks.collect::<Vec<_>>());
            let routes = routes(4, vec![unit, processor()]);
            let film = fast(codec, rate);
            let now = routes.now(Path::new("film")).await;
            let made = now.convert(&film, wanted);
            let expected = manages.then(|| wanted.clone());
            assert_eq!(made, expected, "{speeds:?} for {codec} at {rate}");
        }
    }

    #[tokio::test]
    async fn no_part_of_a_conversion_is_too_slow_for_its_film() {
        let graphics = |colours, speeds: [f64; 5]| {
            let tasks = TESTED.iter().map(|one| one.0).zip(speeds);
            let mut device = graphics(0, &tasks.collect::<Vec<_>>());
            if let Route::Graphics(one) = &mut device.route {
                one.colours = colours;
            }
            device
        };
        let software = |h264, sdr| Unit {
            speeds: [(Task::H264, h264), (Task::Sdr, sdr)].into(),
            ..processor()
        };
        // Intel's Core i7-8700K with its UHD 630, and Apple's M2 Pro.
        let uhd = graphics(Colours::OpenCl, [14.8, 5.6, 1.3, 6.7, 13.6]);
        let intel = [uhd, software(10.2, 4.4)];
        let pro = graphics(Colours::Device, [8.7, 8.2, 2.3, 8.3, 8.3]);
        let apple = [pro, software(32.3, 10.5)];
        let dolby = VideoTrack {
            dolby_vision: Some(DolbyVision {
                profile: 5,
                level: 6,
                compatibility: 0,
                enhancement_layer: false,
            }),
            ..film("hevc", 3840, "sdr")
        };
        let turned = VideoTrack {
            rotation: 90,
            ..fast("hevc", 60)
        };
        let wanted = target(VideoCodec::H264, 3840, Transfer::Sdr);
        for (threads, units, film, height) in [
            (8, &intel[1..], film("hevc", 3840, "pq"), Some(1080)),
            (8, &intel, film("hevc", 3840, "pq"), Some(2160)),
            // Intel's driver takes longer for these colours.
            (8, &intel, dolby, Some(1080)),
            // The processor changes these, and Apple's is much faster.
            (8, &intel, film("hevc", 3840, "hlg"), Some(1080)),
            (10, &apple, film("hevc", 3840, "hlg"), Some(2160)),
            // The processor reads these, and turns the last one as well.
            (8, &intel, film("av1", 3840, "pq"), Some(2160)),
            (8, &intel, fast("av1", 120), None),
            (8, &intel, turned, Some(1080)),
        ] {
            let routes = routes_with(PACKAGED, threads, units.to_vec());
            let now = routes.now(Path::new("film")).await;
            let made = now.convert(&film, &wanted).map(|one| one.height);
            assert_eq!(made, height, "{units:?} {film:?}");
        }
    }

    #[tokio::test]
    async fn a_device_with_nothing_else_to_do_takes_a_heavy_film() {
        let (easy, heavy) = (film("hevc", 1920, "sdr"), fast("hevc", 60));
        let wanted = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let unit = graphics(0, &TESTED);
        let routes = routes(4, vec![unit.clone(), processor()]);
        let features = routes.features().await.unwrap();
        let path = Path::new("film");
        let now = async || routes.now(path).await;
        let begin =
            |film| routes.begin(1, &features, &unit.route, film, &wanted);
        let made = now().await.convert(&heavy, &wanted);
        assert_eq!(made, Some(wanted.clone()));
        assert_eq!(
            now().await.choose(&heavy, &wanted),
            Some(unit.route.clone())
        );

        // Not at the cost of another viewer.
        let busy = begin(&easy);
        assert_eq!(now().await.convert(&heavy, &wanted), None);
        assert!(now().await.convert_alone(&heavy, &wanted).is_some());
        drop(busy);

        // Nor again, once it was too slow.
        let busy = begin(&heavy);
        busy.fell_behind(0.5, &features, path, &heavy, &wanted);
        drop(busy);
        assert_eq!(now().await.convert(&heavy, &wanted), None);
        assert!(now().await.convert(&easy, &wanted).is_some());
    }

    #[tokio::test]
    async fn work_moves_on_from_a_route_that_is_full_or_fails() {
        let film = film("hevc", 3840, "pq");
        let wanted = target(VideoCodec::Hevc, 3840, Transfer::Pq);
        let (first, second) = (graphics(0, &TESTED), graphics(1, &TESTED));
        let units = vec![first.clone(), second.clone(), processor()];
        let routes = routes(4, units);
        let path = Path::new("film");
        let choose = async |path: &Path| {
            let now = routes.now(path).await;
            now.choose(&film, &wanted).unwrap()
        };
        assert_eq!(choose(path).await, first.route);

        // Twice as fast as the film at best: no room for a second one.
        let features = routes.features().await.unwrap();
        let busy = routes.begin(0, &features, &first.route, &film, &wanted);
        assert_eq!(choose(path).await, second.route);
        drop(busy);
        assert_eq!(choose(path).await, first.route);

        // One film may be to blame for a failure, but not two.
        routes.failed(&first.route, path);
        assert_eq!(choose(path).await, second.route);
        let other = Path::new("other");
        assert_eq!(choose(other).await, first.route);
        routes.failed(&first.route, other);
        assert_eq!(choose(Path::new("third")).await, second.route);
        // The processor is tried again when nothing else is left.
        routes.failed(&Route::Software, path);
        assert_eq!(choose(path).await, second.route);
        routes.failed(&second.route, path);
        assert_eq!(choose(path).await, Route::Software);
    }

    #[tokio::test]
    async fn a_machine_that_falls_behind_is_given_less() {
        let film = film("hevc", 1920, "sdr");
        let wanted = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let path = Path::new("film");
        for (speed, helps, height) in [(0.9, true, 720), (0.05, false, 480)] {
            let routes = routes(8, vec![processor()]);
            let features = routes.features().await.unwrap();
            let busy =
                routes.begin(0, &features, &Route::Software, &film, &wanted);
            let better =
                busy.fell_behind(speed, &features, path, &film, &wanted);
            assert_eq!(better, helps, "{speed}");
            drop(busy);
            // The next film starts with what was learnt.
            let now = routes.now(Path::new("another")).await;
            let made = now.convert(&film, &wanted).unwrap();
            assert_eq!(made.height, height, "{speed}");
        }
    }

    #[test]
    fn graphics_decode_av1_only_if_they_showed_that_they_can() {
        let wanted = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let decodes = |codec, colours, av1| {
            let route = Route::Graphics(Graphics {
                device: Device::Vaapi("/dev/dri/renderD128".into()),
                low_power: false,
                colours,
                deinterlaces: true,
                av1,
            });
            let film = film(codec, 3840, "pq");
            let recipe = route.recipe(&Features::of(COMMON), &film, &wanted);
            recipe.input.iter().any(|one| one == "-hwaccel")
        };
        for colours in [Colours::Processor, Colours::VulkanDecoded] {
            assert!(decodes("hevc", colours, false));
            assert!(!decodes("av1", colours, false));
            assert!(decodes("av1", colours, true));
        }
    }

    #[tokio::test]
    async fn a_small_story_does_not_exclude_other_software_playback() {
        let routes = routes(8, vec![processor()]);
        let features = routes.features().await.unwrap();
        let small = film("h264", 640, "sdr");
        let wanted = target(VideoCodec::H264, 640, Transfer::Sdr);
        let edit = routes.begin_story().unwrap();
        edit.story_part(&features, &small, &wanted);
        let now = routes.now(Path::new("film")).await;
        assert_eq!(now.others, 1);
        assert!(now.units[0].busy > 0.0);
        assert!(now.convert(&small, &wanted).is_some());
        assert!(routes.begin_story().is_none());
        // A heavier next part uses the same slot and updates its load.
        edit.story_part(&features, &film("hevc", 3840, "pq"), &wanted);
        let next = routes.now(Path::new("film")).await;
        assert_eq!(next.others, 1);
        assert!(next.units[0].busy > now.units[0].busy);
        drop(edit);
        assert_eq!(routes.conversions(), 0);
    }

    #[tokio::test]
    async fn story_and_playback_share_the_owner_limit() {
        let film = film("hevc", 1920, "sdr");
        let wanted = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let routes = routes(8, vec![processor()]);
        let features = routes.features().await.unwrap();
        routes.limit(ConversionLimits {
            at_once: Some(1),
            ..ConversionLimits::default()
        });
        let player = routes.stream();
        let start = || {
            routes.begin(player, &features, &Route::Software, &film, &wanted)
        };
        // The player may already have its ID when an edit starts.
        let edit = routes.begin_story().unwrap();
        let now = routes.now_without(Some(player), Path::new("film")).await;
        assert_eq!(now.others, 1);
        assert!(now.convert(&film, &wanted).is_none());
        drop(edit);
        let playing = start();
        assert!(routes.begin_story().is_none());
        drop(playing);
        assert!(routes.begin_story().is_some());
    }

    #[tokio::test]
    async fn the_owner_sets_the_limits() {
        let film = film("hevc", 1920, "sdr");
        let wanted = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let unit = graphics(0, &TESTED);
        let routes = routes(8, vec![unit.clone(), processor()]);
        let features = routes.features().await.unwrap();
        // 5 of them on the card, and one more on the processor.
        assert_eq!(routes.room(), 6);

        routes.limit(ConversionLimits {
            at_once: Some(1),
            largest: Quality::P720,
            ..ConversionLimits::default()
        });
        let now = async || routes.now(Path::new("film")).await;
        let made = |now: Now| now.convert(&film, &wanted).is_some();
        assert!(made(now().await));
        assert_eq!(now().await.largest(), (1280, 720));
        let stream = routes.stream();
        let begin =
            || routes.begin(stream, &features, &unit.route, &film, &wanted);
        // One player that changes from one quality to another.
        let busy = [begin(), begin()];
        assert_eq!(routes.conversions(), 1);
        assert!(!made(now().await));
        assert!(now().await.convert_alone(&film, &wanted).is_some());
        // Unless that stream ends for this one, or this film plays already.
        let path = Path::new("film");
        assert!(made(routes.now_without(Some(stream), path).await));
        assert!(made(now().await.going_on()));
        assert_eq!(now().await.going_on().largest(), (1280, 720));
        drop(busy);
        assert!(made(now().await));

        routes.limit(ConversionLimits {
            convert: false,
            ..ConversionLimits::default()
        });
        assert!(!now().await.works());
    }

    #[tokio::test]
    async fn a_route_is_not_used_for_what_it_did_wrong() {
        let without = |task| {
            let speeds = TESTED.iter().copied().filter(|one| one.0 != task);
            graphics(0, &speeds.collect::<Vec<_>>())
        };
        let hdr = film("hevc", 3840, "pq");
        let mut old = film("mpeg2video", 1920, "sdr");
        old.interlaced = true;
        let to_sdr = target(VideoCodec::H264, 1920, Transfer::Sdr);
        let to_hdr = target(VideoCodec::Hevc, 3840, Transfer::Pq);
        for (task, film, wanted) in [
            (Task::Sdr, &hdr, &to_sdr),
            (Task::Hdr, &hdr, &to_hdr),
            (Task::Interlaced, &old, &to_sdr),
        ] {
            let chosen = async |unit: Unit| {
                let routes = routes(64, vec![unit, processor()]);
                let now = routes.now(Path::new("film")).await;
                now.choose(film, wanted).unwrap()
            };
            assert_eq!(chosen(without(task)).await, Route::Software);
            assert_ne!(chosen(graphics(0, &TESTED)).await, Route::Software);
        }
    }
}
