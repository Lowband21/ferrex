//! Learning once what a machine can do, and remembering it.
//!
//! Every attempt is written down before it starts. One that took the whole
//! machine down, or the server more than once, is therefore known after the
//! restart, and never made again.

use super::{
    Colours, Graphics, Route, Routes, Task, Unit,
    devices::{self, Device, Found, Maker},
    trial::Bench,
};
use crate::tools::Tools;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;

/// Raised when trials change so much that earlier results mean nothing.
const VERSION: u32 = 1;

/// What came of trying everything this machine has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Survey {
    version: u32,
    pub ffmpeg: String,
    pub examined: Vec<Examined>,
}

impl Survey {
    /// Whether this machine may be faster than it seems.
    pub fn was_disturbed(&self) -> bool {
        let mut attempts = self.examined.iter().flat_map(|one| &one.attempts);
        attempts.any(|one| one.disturbed)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Examined {
    pub subject: Subject,
    /// The driver that answered, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
    pub attempts: Vec<Attempt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Processor { threads: usize },
    Graphics(Found),
}

impl Subject {
    /// Whether this is the same device in the same place. A screen comes and
    /// goes.
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Graphics(one), Self::Graphics(other)) => {
                (&one.device, &one.identity) == (&other.device, &other.identity)
            }
            _ => self == other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    pub task: Task,
    pub route: Route,
    pub outcome: Outcome,
    /// Other programs kept the processor busy, so this may be too slow, or
    /// may have failed only for that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disturbed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Under way, or cut short together with the server.
    Started {
        boot: Option<String>,
        /// For the second time.
        #[serde(default)]
        again: bool,
    },
    /// How many times faster than the film it was.
    Speed(f64),
    Failed(String),
}

impl Attempt {
    fn is(&self, task: Task, route: &Route) -> bool {
        self.task == task && self.route == *route
    }

    /// Whether the server or the whole machine stopped during this, or may
    /// have.
    pub(super) fn was_fatal(&self) -> bool {
        match &self.outcome {
            Outcome::Started { .. } => true,
            Outcome::Failed(why) => why == FATAL,
            Outcome::Speed(_) => false,
        }
    }
}

pub(super) const FATAL: &str = "everything stopped during this";

/// While this exists, the hardware is being tried.
struct Testing<'a>(&'a Routes);

impl<'a> Testing<'a> {
    /// `None` when somebody does that already.
    fn begin(routes: &'a Routes) -> Option<Self> {
        let already = std::mem::replace(&mut routes.state().testing, true);
        (!already).then_some(Self(routes))
    }
}

impl Drop for Testing<'_> {
    fn drop(&mut self) {
        self.0.state().testing = false;
    }
}

impl Routes {
    pub fn is_testing(&self) -> bool {
        self.state().testing
    }

    /// Tries every device of this machine and uses those that work. What is
    /// known already, from the file at `known`, is not tried again.
    pub async fn explore(&self, known: &Path) {
        self.examine(known, |_| true, PATIENCE).await;
    }

    /// Tries what was disturbed once more, as soon as nothing else keeps this
    /// machine busy. Ends when nothing is left of that.
    pub async fn explore_in_quiet(&self, known: &Path) {
        let mut pause = Duration::from_secs(600);
        while self.survey().is_some_and(|one| one.was_disturbed()) {
            tokio::time::sleep(pause).await;
            if self.conversions() == 0 && !is_busy().await {
                self.examine(known, |one| !one.disturbed, PATIENCE).await;
                // Some machines are never quiet for long enough.
                pause *= 2;
            }
        }
    }

    /// Tries everything once more, in case a driver or a permission is there
    /// now. Only what took the server or the whole machine down is not.
    pub async fn explore_again(&self, known: &Path) {
        {
            let mut state = self.state();
            state.failures.clear();
            state.strains.clear();
        }
        self.examine(known, Attempt::was_fatal, PATIENCE).await;
    }

    /// To be called when the server ended [`Self::explore`] early because it
    /// stops as it should. That is not the fault of what was being tried.
    pub async fn leave_off(known: &Path) {
        let Some(mut survey) = read(known).await else {
            return;
        };
        for one in &mut survey.examined {
            one.attempts.retain_mut(|one| match &mut one.outcome {
                Outcome::Started { again, .. } => std::mem::take(again),
                Outcome::Speed(_) | Outcome::Failed(_) => true,
            });
        }
        write(known, &survey).await;
    }

    async fn examine(
        &self,
        known: &Path,
        keep: fn(&Attempt) -> bool,
        patience: Duration,
    ) {
        let Some(_testing) = Testing::begin(self) else {
            return;
        };
        let features = match self.features().await {
            Ok(features) => features,
            Err(error) => {
                tracing::error!(%error, "nothing can be converted");
                return;
            }
        };
        let place = known.with_extension("trial");
        let bench = match Bench::new(self.tools(), place.clone()).await {
            Ok(bench) => bench,
            Err(error) => {
                tracing::error!(%error, path = %place.display(),
                    "graphics devices were not tried");
                return;
            }
        };
        let mut earlier = read(known)
            .await
            .filter(|one| one.ffmpeg == features.version)
            .unwrap_or_default();
        for one in &mut earlier.examined {
            one.attempts.retain(keep);
        }
        let mut surveyor = Surveyor {
            routes: self,
            bench,
            file: known,
            patience,
            boot: boot(),
            survey: Survey {
                version: VERSION,
                ffmpeg: features.version.clone(),
                examined: Vec::new(),
            },
        };
        for found in devices::find(Path::new("/")) {
            let driver = match found.problem {
                None => driver(self.tools(), &found.device).await,
                Some(_) => None,
            };
            surveyor.add(Subject::Graphics(found), driver, &earlier);
        }
        let threads = self.0.threads;
        surveyor.add(Subject::Processor { threads }, None, &earlier);

        let before = self.state().units.clone();
        let mut units = Vec::new();
        for n in 0..surveyor.survey.examined.len() {
            units.extend(match surveyor.survey.examined[n].subject.clone() {
                Subject::Processor { .. } => Some(surveyor.processor(n).await),
                Subject::Graphics(found) => {
                    let unit = surveyor.graphics(n, &found).await;
                    report(&surveyor.survey.examined[n], unit.as_ref());
                    unit
                }
            });
            // Viewers need not wait until everything has been tried. What is
            // tried once more goes on as before until its turn comes.
            let untried = &surveyor.survey.examined[n + 1..];
            let mut usable = units.clone();
            let left = before.iter().filter(|unit| {
                untried.iter().any(|one| one.is_about(&unit.route))
            });
            usable.extend(left.cloned());
            self.use_these(usable, &surveyor.survey);
        }
        let _ = tokio::fs::remove_dir_all(place).await;
    }

    fn use_these(&self, mut units: Vec<Unit>, survey: &Survey) {
        if units.iter().all(|unit| unit.route != Route::Software) {
            units.push(Unit {
                route: Route::Software,
                speeds: BTreeMap::new(),
            });
        }
        let speed = |unit: &Unit| match unit.route {
            Route::Software => 0.0,
            Route::Graphics(_) => {
                unit.speeds.get(&Task::H264).copied().unwrap_or(0.0)
            }
        };
        units.sort_by(|a, b| speed(b).total_cmp(&speed(a)));
        let mut state = self.state();
        state.units = units;
        state.survey = Some(Arc::new(survey.clone()));
    }
}

/// Says in the log what will be used, and what is wrong with what will not.
fn report(examined: &Examined, unit: Option<&Unit>) {
    let Subject::Graphics(found) = &examined.subject else {
        return;
    };
    let device = &found.identity;
    let driver = examined.driver.as_deref().unwrap_or("unknown");
    if let Some(unit) = unit {
        tracing::info!(%device, driver, route = ?unit.route,
            speeds = ?unit.speeds, "a graphics device converts video");
    } else {
        let advice = examined.advice().unwrap_or_default();
        tracing::warn!(%device, driver, %advice,
            attempts = ?examined.attempts, "a graphics device is not used");
    }
}

struct Surveyor<'a> {
    routes: &'a Routes,
    bench: Bench,
    file: &'a Path,
    /// How much longer to wait for other programs, over all trials.
    patience: Duration,
    boot: Option<String>,
    survey: Survey,
}

impl Surveyor<'_> {
    /// Keeps what is known about the same device with the same driver.
    fn add(
        &mut self,
        subject: Subject,
        driver: Option<String>,
        earlier: &Survey,
    ) {
        let mut same = earlier.examined.iter();
        let same = same
            .find(|one| one.subject.is(&subject) && one.driver == driver)
            .map(|one| one.attempts.clone());
        self.survey.examined.push(Examined {
            subject,
            driver,
            attempts: same.unwrap_or_default(),
        });
    }

    async fn processor(&mut self, n: usize) -> Unit {
        let route = Route::Software;
        let mut speeds = BTreeMap::new();
        for task in [Task::H264, Task::Sdr] {
            if let Some(speed) = self.attempt(n, task, &route).await {
                speeds.insert(task, speed);
            }
        }
        Unit { route, speeds }
    }

    /// Finds the best way to use a device, one part of the work at a time.
    async fn graphics(&mut self, n: usize, found: &Found) -> Option<Unit> {
        if found.problem.is_some() {
            return None;
        }
        let plain = Graphics {
            device: found.device.clone(),
            low_power: false,
            colours: Colours::Processor,
            deinterlaces: false,
            av1: false,
        };
        let mut speeds = BTreeMap::new();
        let encoders = match found.maker {
            Maker::Intel => &[false, true][..],
            _ => &[false],
        };
        let ways = encoders.iter().map(|low_power| Graphics {
            low_power: *low_power,
            ..plain.clone()
        });
        let ways = ways.collect();
        let way = self.best(n, Task::H264, ways, &mut speeds).await?;
        for task in [Task::Hevc, Task::Hdr] {
            self.best(n, task, vec![way.clone()], &mut speeds).await;
        }
        let colours = match found.maker {
            Maker::Intel => &[
                Colours::OpenCl,
                Colours::Device,
                Colours::Vulkan,
                Colours::Processor,
            ][..],
            Maker::Amd => {
                &[Colours::VulkanDecoded, Colours::Vulkan, Colours::Processor]
            }
            Maker::Nvidia => {
                &[Colours::Device, Colours::Vulkan, Colours::Processor]
            }
            Maker::Apple => &[Colours::Device, Colours::Processor],
        };
        // A shader that hangs takes the screen with it, and the work of
        // whoever sits in front of it.
        let ways = colours.iter().filter(|colours| {
            let shader =
                matches!(colours, Colours::Vulkan | Colours::VulkanDecoded);
            !(found.screen && shader)
        });
        let ways = ways.map(|colours| Graphics {
            colours: *colours,
            ..way.clone()
        });
        let ways = ways.collect();
        let recolours = self.best(n, Task::Sdr, ways, &mut speeds).await;
        let way = recolours.unwrap_or(way);
        let ways = [true, false].map(|deinterlaces| Graphics {
            deinterlaces,
            ..way.clone()
        });
        let ways = ways.to_vec();
        let smooth = self.best(n, Task::Interlaced, ways, &mut speeds).await;
        let way = smooth.unwrap_or(way);
        let newer = Graphics {
            av1: true,
            ..way.clone()
        };
        let newer = self.best(n, Task::Av1, vec![newer], &mut speeds).await;
        Some(Unit {
            route: Route::Graphics(newer.unwrap_or(way)),
            speeds,
        })
    }

    /// The first of these ways that does `task` right and in little time,
    /// or else the fastest that does it right.
    async fn best(
        &mut self,
        n: usize,
        task: Task,
        ways: Vec<Graphics>,
        speeds: &mut BTreeMap<Task, f64>,
    ) -> Option<Graphics> {
        const LITTLE: f64 = 4.0;
        let mut best = None;
        for way in ways {
            let route = Route::Graphics(way.clone());
            let Some(speed) = self.attempt(n, task, &route).await else {
                continue;
            };
            if best.as_ref().is_none_or(|(_, other)| speed > *other) {
                best = Some((way, speed));
            }
            if speed >= LITTLE {
                break;
            }
        }
        let (way, speed) = best?;
        speeds.insert(task, speed);
        Some(way)
    }

    /// How fast `route` does `task`, or `None` when it does it wrong.
    async fn attempt(
        &mut self,
        n: usize,
        task: Task,
        route: &Route,
    ) -> Option<f64> {
        let mut attempts = self.survey.examined[n].attempts.iter();
        let before = attempts.find(|one| one.is(task, route));
        let again = match before.map(|one| &one.outcome) {
            Some(Outcome::Speed(speed)) => return Some(*speed),
            Some(Outcome::Failed(_)) => return None,
            Some(Outcome::Started { boot, again })
                if *again || *boot != self.boot =>
            {
                let why = Outcome::Failed(FATAL.to_owned());
                self.note(n, task, route, why, false).await;
                return None;
            }
            Some(Outcome::Started { .. }) => true,
            None => false,
        };
        self.wait_for_quiet().await;
        let boot = self.boot.clone();
        let started = Outcome::Started { boot, again };
        self.note(n, task, route, started, false).await;
        let begun = Clocks::read();
        let speed = self.bench.run(task, route).await;
        // FFmpeg's own time counts once it has ended. One that was stopped
        // takes a moment for that.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let disturbed = were_busy_since(begun);
        let speed = speed.map(|speed| (speed * 100.0).round() / 100.0);
        let outcome = match &speed {
            Ok(speed) => Outcome::Speed(*speed),
            Err(fault) => Outcome::Failed(fault.clone()),
        };
        self.note(n, task, route, outcome, disturbed).await;
        speed.ok()
    }

    /// Trials, conversions and other programs would slow each other down. A
    /// server that never rests is measured as it is.
    async fn wait_for_quiet(&mut self) {
        const LONGEST: Duration = Duration::from_secs(600);
        const PAUSE: Duration = Duration::from_secs(2);
        let start = Instant::now();
        while self.routes.conversions() > 0 && start.elapsed() < LONGEST {
            tokio::time::sleep(PAUSE).await;
        }
        while is_busy().await {
            let Some(left) = self.patience.checked_sub(PAUSE) else {
                return;
            };
            self.patience = left;
            tokio::time::sleep(PAUSE).await;
        }
    }

    /// Writes an outcome down, for good before anything else happens.
    async fn note(
        &mut self,
        n: usize,
        task: Task,
        route: &Route,
        outcome: Outcome,
        disturbed: bool,
    ) {
        let attempts = &mut self.survey.examined[n].attempts;
        attempts.retain(|one| !one.is(task, route));
        attempts.push(Attempt {
            task,
            route: route.clone(),
            outcome,
            disturbed,
        });
        write(self.file, &self.survey).await;
    }
}

/// What an earlier survey left at `known`.
async fn read(known: &Path) -> Option<Survey> {
    let text = tokio::fs::read(known).await.ok()?;
    let survey = serde_json::from_slice::<Survey>(&text).ok()?;
    (survey.version == VERSION).then_some(survey)
}

async fn write(known: &Path, survey: &Survey) {
    let write = async {
        let text = serde_json::to_vec_pretty(survey)?;
        let new: PathBuf = known.with_extension("new");
        let mut file = tokio::fs::File::create(&new).await?;
        file.write_all(&text).await?;
        file.sync_all().await?;
        tokio::fs::rename(&new, known).await
    };
    if let Err(error) = write.await {
        tracing::warn!(%error, "what was learnt will be forgotten");
    }
}

/// How long a survey waits for other programs. Until it is over the processor
/// converts everything.
const PATIENCE: Duration = Duration::from_secs(60);

/// Whether other programs keep the processor busy right now.
async fn is_busy() -> bool {
    let begun = Clocks::read();
    tokio::time::sleep(Duration::from_millis(250)).await;
    were_busy_since(begun)
}

/// Whether other programs have used so much of the processor that a trial
/// would show it.
fn were_busy_since(begun: Option<Clocks>) -> bool {
    const MUCH: f64 = 0.3;
    let clocks = begun.zip(Clocks::read());
    let share = clocks.and_then(|(begun, now)| now.others_since(&begun));
    share.is_some_and(|share| share > MUCH)
}

/// What the processor has spent its time on. Only Linux tells.
struct Clocks {
    all: u64,
    idle: u64,
    /// On programs that the server started and that have ended.
    own: u64,
}

impl Clocks {
    fn read() -> Option<Self> {
        let read = |path| std::fs::read_to_string(path).ok();
        Self::parse(&read("/proc/stat")?, &read("/proc/self/stat")?)
    }

    fn parse(machine: &str, server: &str) -> Option<Self> {
        let words = machine.lines().next()?.strip_prefix("cpu ")?;
        // What is left is time of virtual machines, which counts already.
        let times = words.split_whitespace().take(8).map(str::parse::<u64>);
        let times = times.collect::<Result<Vec<_>, _>>().ok()?;
        // The name before this may have blanks and brackets.
        let (_, words) = server.rsplit_once(')')?;
        let own = words.split_whitespace().skip(13).take(2);
        let own = own.map(str::parse::<u64>).sum::<Result<u64, _>>().ok()?;
        Some(Self {
            all: times.iter().sum(),
            // Idle, or idle until a disk answers.
            idle: times.get(3)? + times.get(4)?,
            own,
        })
    }

    /// The share of the processor that other programs have used.
    fn others_since(&self, begun: &Self) -> Option<f64> {
        let all = self.all.checked_sub(begun.all).filter(|all| *all > 0)?;
        let idle = self.idle.saturating_sub(begun.idle);
        let own = self.own.saturating_sub(begun.own);
        let others = all.saturating_sub(idle).saturating_sub(own);
        Some(others as f64 / all as f64)
    }
}

/// Changes whenever the machine starts.
fn boot() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id");
    Some(id.ok()?.trim().to_owned())
}

/// The name and version of what drives a device.
async fn driver(tools: &Tools, device: &Device) -> Option<String> {
    match device {
        Device::Vaapi(node) => {
            let mut command = tools.ffmpeg();
            command
                .args(["-hide_banner", "-v", "verbose", "-init_hw_device"])
                .arg(format!("vaapi=gpu:{}", node.display()));
            let said = Tools::messages(command, Duration::from_secs(20)).await;
            let mut lines = said.lines();
            let name =
                lines.find_map(|line| line.split_once("VAAPI driver: "))?.1;
            Some(name.trim_end_matches('.').to_owned())
        }
        Device::Nvidia(_) => {
            let about = std::fs::read_to_string("/proc/driver/nvidia/version");
            Some(about.ok()?.lines().next()?.to_owned())
        }
        Device::Apple => {
            const VERSION: &str =
                "/System/Library/CoreServices/SystemVersion.plist";
            let about = std::fs::read_to_string(VERSION).ok()?;
            let version = about.split("<key>ProductVersion</key>").nth(1)?;
            let version = version.split("<string>").nth(1)?;
            Some(format!("macOS {}", version.split('<').next()?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is known about the processor, which every machine has.
    fn processor(survey: &mut Survey) -> &mut Vec<Attempt> {
        let last = survey.examined.last_mut().unwrap();
        assert!(matches!(last.subject, Subject::Processor { .. }));
        &mut last.attempts
    }

    fn is_speed(one: &Attempt) -> bool {
        matches!(one.outcome, Outcome::Speed(_))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_learnt_once_is_not_tried_again() {
        let _turn = crate::TRANSCODING.write().await;
        let directory = tempfile::tempdir().unwrap();
        let known = directory.path().join("hardware.json");
        let examine = async |keep: fn(&Attempt) -> bool| {
            let routes = Routes::new(Tools::new("ffmpeg", "ffprobe"));
            routes.examine(&known, keep, Duration::ZERO).await;
            let survey = routes.survey().expect("something was found");
            let written = std::fs::read(&known).unwrap();
            let written: Survey = serde_json::from_slice(&written).unwrap();
            assert_eq!(*survey, written);
            written
        };
        let explore = async || examine(|_| true).await;
        let mut survey = explore().await;
        // Other programs can spoil an attempt. The server tries it again too.
        for _ in 0..5 {
            let spoiled = |one: &Attempt| one.disturbed && !is_speed(one);
            if !processor(&mut survey).iter().any(spoiled) {
                break;
            }
            survey = examine(|_| false).await;
        }
        let found = processor(&mut survey);
        let tasks = found.iter().map(|one| one.task).collect::<Vec<_>>();
        assert_eq!(tasks, [Task::H264, Task::Sdr]);
        assert!(found.iter().all(is_speed), "{found:?}");

        // A server that stopped as it should made nothing worse.
        let count = found.len();
        for (again, left) in [(false, count - 1), (true, count)] {
            let mut survey = survey.clone();
            let found = processor(&mut survey);
            found[1].outcome = Outcome::Started {
                boot: boot(),
                again,
            };
            std::fs::write(&known, serde_json::to_vec(&survey).unwrap())
                .unwrap();
            Routes::leave_off(&known).await;
            let mut survey = read(&known).await.unwrap();
            assert_eq!(processor(&mut survey).len(), left);
        }

        let found = processor(&mut survey);
        found[0].outcome = Outcome::Speed(123.0);
        let earlier = Some("an earlier one".to_owned());
        for (boot, again, tried) in [
            // The machine went down with it.
            (earlier, false, false),
            // Only the server did, and then once more.
            (boot(), false, true),
            (boot(), true, false),
        ] {
            let started = Outcome::Started { boot, again };
            processor(&mut survey)[1].outcome = started.clone();
            let text = serde_json::to_vec(&survey).unwrap();
            std::fs::write(&known, text).unwrap();
            survey = explore().await;
            let found = processor(&mut survey);
            assert_eq!(found[0].outcome, Outcome::Speed(123.0));
            assert_eq!(!found[1].was_fatal(), tried, "{started:?}: {found:?}");
        }

        // What was disturbed counts until it is tried in quiet.
        processor(&mut survey)[0].disturbed = true;
        assert!(survey.was_disturbed());
        std::fs::write(&known, serde_json::to_vec(&survey).unwrap()).unwrap();
        assert_eq!(explore().await, survey);
        let mut survey = examine(|one| !one.disturbed).await;
        let mut found = processor(&mut survey).iter();
        let first = found.find(|one| one.task == Task::H264).unwrap();
        assert_ne!(first.outcome, Outcome::Speed(123.0));
    }

    #[test]
    fn only_the_work_of_other_programs_disturbs() {
        let clocks = |machine: &str, own: u64| {
            let server =
                format!("7 (a) b) S 1 7 7 0 -1 4 9 9 0 0 5 5 {own} 3 20");
            Clocks::parse(machine, &server)
        };
        let begun = "cpu  100 0 50 1000 200 0 10 0 70 0\ncpu0 1 2 3";
        let begun = clocks(begun, 40).unwrap();
        for (machine, own, share) in [
            ("cpu  130 0 60 1050 210 0 10 0 99 0\n", 40, Some(0.4)),
            ("cpu  130 0 60 1050 210 0 10 0 99 0\n", 65, Some(0.15)),
            ("cpu  130 0 60 1050 210 0 10 0 99 0\n", 90, Some(0.0)),
            // It waited for a disk.
            ("cpu  100 0 50 1080 220 0 10 0 70 0\n", 40, Some(0.0)),
            ("cpu  100 0 50 1000 200 0 10 0 70 0\n", 40, None),
        ] {
            let now = clocks(machine, own).unwrap();
            assert_eq!(now.others_since(&begun), share, "{machine}{own}");
        }
        assert!(clocks("", 40).is_none());
    }
}
