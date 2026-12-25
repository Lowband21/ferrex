//! Measures the machine, all the time and at little cost.
//!
//! Everything comes from files the system keeps anyway. What this machine or
//! container does not tell is left out rather than guessed.

use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_console::machine::{KEPT, Lane, Measurements, Unit};
use ferrexctl::util::is_mapped;
use std::{
    collections::VecDeque,
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// Between two measurements.
const EVERY: Duration = Duration::from_secs(2);
/// Linux counts processor time in hundredths of a second.
const TICKS: f64 = 100.0;
/// The size of a sector in `/proc/diskstats`, whatever the disk uses.
const SECTOR: f64 = 512.0;

/// The measurements of the last fifteen minutes.
#[derive(Debug, Clone, Default)]
pub struct Machine(Arc<Mutex<Kept>>);

#[derive(Debug, Default)]
struct Kept {
    last: u64,
    lanes: Vec<(Lane, VecDeque<f32>)>,
}

impl Machine {
    /// What was measured after the given number.
    pub fn after(&self, after: u64, started: DateTime<Utc>) -> Measurements {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // A number from before a restart is larger than any of ours.
        let news = match kept.last.checked_sub(after) {
            Some(news) => usize::try_from(news).unwrap_or(KEPT),
            None => KEPT,
        };
        let lanes = kept.lanes.iter().map(|(lane, values)| Lane {
            values: values
                .iter()
                .skip(values.len().saturating_sub(news))
                .copied()
                .collect(),
            ..lane.clone()
        });
        Measurements {
            last: kept.last,
            started_at: started.to_rfc3339_opts(SecondsFormat::Secs, true),
            every_ms: EVERY.as_millis() as u64,
            lanes: lanes.collect(),
        }
    }

    fn keep(&self, lanes: Vec<Lane>) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.last += 1;
        for mut lane in lanes {
            let values = std::mem::take(&mut lane.values);
            let known =
                kept.lanes.iter_mut().find(|(one, _)| one.id == lane.id);
            match known {
                Some((one, all)) => {
                    *one = lane;
                    all.extend(values);
                    let extra = all.len().saturating_sub(KEPT);
                    all.drain(..extra);
                }
                None => kept.lanes.push((lane, values.into())),
            }
        }
    }
}

/// Measures until the server stops. `disk` lies on the disk that matters.
pub async fn watch(machine: Machine, disk: PathBuf, stop: CancellationToken) {
    let mut ticks = tokio::time::interval(EVERY);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut meter = Meter::new(&disk);
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            _ = ticks.tick() => {}
        }
        // Reading these takes well under a millisecond, but a machine in
        // trouble may take longer, and nobody else should wait for it.
        let measured = tokio::task::spawn_blocking(move || {
            let lanes = meter.read();
            (meter, lanes)
        });
        let Ok((back, lanes)) = measured.await else {
            return;
        };
        meter = back;
        if !lanes.is_empty() {
            machine.keep(lanes);
        }
    }
}

/// Remembers the last counts, since most files only count upwards.
#[derive(Debug)]
struct Meter {
    disk: Option<(u32, u32)>,
    graphics: Vec<Graphics>,
    before: Option<(Instant, Counts)>,
}

#[derive(Debug, Clone, Default)]
struct Counts {
    /// Busy and all processor time.
    processor: Option<(f64, f64)>,
    /// Processor time of this process and its converters, in seconds.
    own: Option<f64>,
    disk: Option<f64>,
    sent: Option<f64>,
    /// Milliseconds that each graphics unit slept.
    slept: Vec<Option<f64>>,
}

impl Meter {
    fn new(disk: &Path) -> Self {
        Self {
            disk: device(disk),
            graphics: Graphics::find(Path::new("/sys/class/drm")),
            before: None,
        }
    }

    fn read(&mut self) -> Vec<Lane> {
        let text = |path: &str| fs::read_to_string(path).unwrap_or_default();
        let now = Instant::now();
        let disk = self.disk;
        let counts = Counts {
            processor: processor(&text("/proc/stat")),
            own: own_time(&text("/proc/self/stat")),
            disk: disk.and_then(|id| moved(&text("/proc/diskstats"), id)),
            sent: sent(&text("/proc/net/dev")),
            slept: self.graphics.iter().map(Graphics::slept).collect(),
        };
        let before = self.before.replace((now, counts.clone()));
        // The first round only has counts to compare the next one with.
        let Some((then, before)) = before else {
            return Vec::new();
        };
        let seconds = now.duration_since(then).as_secs_f64().max(0.001);
        let grown = |now: Option<f64>, then: Option<f64>| {
            // A counter that starts anew has not run backwards.
            Some((now? - then?).max(0.0))
        };

        let mut lanes = Vec::new();
        let mut lane = |id: &str, title: &str, unit, most, value, own| {
            lanes.push(Lane {
                id: id.into(),
                title: title.into(),
                unit,
                most,
                values: vec![value as f32],
                own,
            });
        };
        if let Some(((busy, all), (busy_then, all_then))) =
            counts.processor.zip(before.processor)
        {
            let all = (all - all_then).max(f64::EPSILON);
            let percent = 100.0 * (busy - busy_then).max(0.0) / all;
            let threads = std::thread::available_parallelism();
            let threads = threads.map_or(1.0, |n| n.get() as f64);
            let own = grown(counts.own, before.own)
                .map(|own| (100.0 * own / seconds / threads).min(100.0));
            lane("processor", "Processor", Unit::Percent, None, percent, own);
        }
        if let Some((used, all)) = memory_here() {
            let own = resident(&text("/proc/self/statm"));
            lane("memory", "Memory", Unit::Bytes, Some(all), used, own);
        }
        for (i, unit) in self.graphics.iter().enumerate() {
            let slept =
                |counts: &Counts| counts.slept.get(i).copied().flatten();
            let busy = unit.busy().or_else(|| {
                let slept = grown(slept(&counts), slept(&before))?;
                Some(100.0 * (1.0 - slept / 1_000.0 / seconds).clamp(0.0, 1.0))
            });
            if let Some(busy) = busy {
                let title = match self.graphics.len() {
                    1 => "Graphics".to_owned(),
                    _ => format!("Graphics {}", i + 1),
                };
                let id = format!("graphics:{i}");
                lane(&id, &title, Unit::Percent, None, busy, None);
            }
        }
        if let Some(bytes) = grown(counts.disk, before.disk) {
            let unit = Unit::BytesPerSecond;
            lane("disk", "Disk", unit, None, bytes / seconds, None);
        }
        if let Some(bytes) = grown(counts.sent, before.sent) {
            let bits = 8.0 * bytes / seconds;
            lane("sending", "Sending", Unit::BitsPerSecond, None, bits, None);
        }
        lanes
    }
}

fn numbers(line: &str) -> Vec<f64> {
    line.split_whitespace()
        .filter_map(|word| word.parse().ok())
        .collect()
}

/// Busy and all time since the machine started.
fn processor(stat: &str) -> Option<(f64, f64)> {
    let times = numbers(stat.lines().next()?.strip_prefix("cpu ")?);
    // user nice system idle iowait irq softirq steal
    let all: f64 = times.iter().take(8).sum();
    let idle = times.get(3)? + times.get(4)?;
    Some((all - idle, all))
}

/// Seconds that this process and its finished children were running.
fn own_time(stat: &str) -> Option<f64> {
    // The name in parentheses can contain anything.
    let times = numbers(&stat[stat.rfind(") ")? + 4..]);
    // After the name and state: utime is the 11th, then stime, cutime, cstime.
    let ticks: f64 = times.get(10..14)?.iter().sum();
    Some(ticks / TICKS)
}

/// Whether a folder is a part of the container, which takes it along when
/// somebody replaces it.
pub fn goes_with_the_container(folder: &Path) -> bool {
    // Only the settings of a container have a PUID.
    let in_container = env::var_os("PUID").is_some();
    let mounts = fs::read_to_string("/proc/self/mountinfo").ok();
    let folder = fs::canonicalize(folder).ok();
    mounts.zip(folder).is_some_and(|(mounts, folder)| {
        in_container && !is_mapped(&mounts, &folder)
    })
}

/// How many bytes of memory there are for this server.
pub fn all_memory() -> Option<u64> {
    memory_here().map(|(_, all)| all as u64)
}

fn memory_here() -> Option<(f64, f64)> {
    let text = |path: &str| fs::read_to_string(path).unwrap_or_default();
    memory(
        &text("/proc/meminfo"),
        &text("/sys/fs/cgroup/memory.max"),
        &text("/sys/fs/cgroup/memory.stat"),
        &text("/sys/fs/cgroup/memory.current"),
    )
}

/// Memory in use and all there is, for the container if it has a limit.
fn memory(
    machine: &str,
    limit: &str,
    stat: &str,
    current: &str,
) -> Option<(f64, f64)> {
    let field = |text: &str, name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<f64>().ok()
    };
    let all = 1024.0 * field(machine, "MemTotal:")?;
    let free = 1024.0 * field(machine, "MemAvailable:")?;
    if let Ok(limit) = limit.trim().parse::<f64>()
        && limit < all
        && let Ok(current) = current.trim().parse::<f64>()
    {
        // Files that were read lately are dropped as soon as room is needed.
        let files = field(stat, "inactive_file ").unwrap_or(0.0);
        return Some(((current - files).max(0.0), limit));
    }
    Some((all - free, all))
}

fn resident(statm: &str) -> Option<f64> {
    let page = rustix::param::page_size() as f64;
    Some(numbers(statm).get(1)? * page)
}

/// The numbers of the disk that a folder lies on.
fn device(folder: &Path) -> Option<(u32, u32)> {
    let numbers = |id| (rustix::fs::major(id), rustix::fs::minor(id));
    let disk = numbers(rustix::fs::stat(folder).ok()?.st_dev);
    let disks = fs::read_to_string("/proc/diskstats").ok()?;
    if moved(&disks, disk).is_some() {
        return Some(disk);
    }
    // Btrfs invents a number for every volume, but says what lies below.
    let mounts = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let below = source(&mounts, &fs::canonicalize(folder).ok()?)?;
    let disk = numbers(rustix::fs::stat(below).ok()?.st_rdev);
    moved(&disks, disk).map(|_| disk)
}

/// The device file that is mounted where a folder lies.
fn source<'a>(mounts: &'a str, folder: &Path) -> Option<&'a str> {
    let mounts = mounts.lines().filter_map(|line| {
        // 36 35 0:41 /root /config rw,noatime shared:1 - btrfs /dev/sda2 rw
        let (about, what) = line.split_once(" - ")?;
        let place = about.split(' ').nth(4)?;
        Some((place, what.split(' ').nth(1)?))
    });
    mounts
        .filter(|(place, _)| folder.starts_with(place))
        // Of two mounts in one place, the later one hides the other.
        .max_by_key(|(place, _)| place.len())
        .map(|(_, device)| device)
        .filter(|device| device.starts_with("/dev/"))
}

/// Bytes read and written since the machine started.
fn moved(diskstats: &str, (major, minor): (u32, u32)) -> Option<f64> {
    let line = diskstats.lines().find(|line| {
        let mut words = line.split_whitespace();
        words.next().and_then(|n| n.parse().ok()) == Some(major)
            && words.next().and_then(|n| n.parse().ok()) == Some(minor)
    })?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let sectors = |at: usize| words.get(at)?.parse::<f64>().ok();
    Some(SECTOR * (sectors(5)? + sectors(9)?))
}

/// Bytes that left through any real network since the machine started.
fn sent(dev: &str) -> Option<f64> {
    let networks = dev.lines().filter_map(|line| line.split_once(':'));
    let sent: Vec<f64> = networks
        .filter(|(name, _)| {
            // What containers and tunnels send leaves through a real one.
            let name = name.trim();
            let inner =
                ["lo", "docker", "br-", "veth", "virbr", "tailscale", "wg"];
            !inner.iter().any(|prefix| name.starts_with(prefix))
        })
        .filter_map(|(_, counts)| numbers(counts).get(8).copied())
        .collect();
    (!sent.is_empty()).then(|| sent.iter().sum())
}

/// A graphics unit that tells how busy it is.
#[derive(Debug)]
enum Graphics {
    /// AMD writes it down.
    Busy(PathBuf),
    /// Intel only counts how long it slept.
    Slept(PathBuf),
}

impl Graphics {
    fn find(cards: &Path) -> Vec<Self> {
        let mut found: Vec<PathBuf> = fs::read_dir(cards)
            .into_iter()
            .flatten()
            .flatten()
            .map(|card| card.path())
            // `card0`, not the sockets `card0-HDMI-A-1`.
            .filter(|path| {
                let name = path.file_name().unwrap_or_default();
                let name = name.to_string_lossy();
                name.strip_prefix("card").is_some_and(|number| {
                    number.chars().all(|digit| digit.is_ascii_digit())
                })
            })
            .collect();
        found.sort();
        let first = |places: [PathBuf; 2]| {
            places
                .into_iter()
                .find(|place| fs::read_to_string(place).is_ok())
        };
        found
            .iter()
            .filter_map(|card| {
                let busy = card.join("device/gpu_busy_percent");
                if fs::read_to_string(&busy).is_ok() {
                    return Some(Self::Busy(busy));
                }
                first([
                    card.join("gt/gt0/rc6_residency_ms"),
                    card.join("device/tile0/gt0/gtidle/idle_residency_ms"),
                ])
                .map(Self::Slept)
            })
            .collect()
    }

    fn busy(&self) -> Option<f64> {
        match self {
            Self::Busy(path) => number_in(path),
            Self::Slept(_) => None,
        }
    }

    fn slept(&self) -> Option<f64> {
        match self {
            Self::Slept(path) => number_in(path),
            Self::Busy(_) => None,
        }
    }
}

fn number_in(path: &Path) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_files_are_read_as_they_are_written() {
        let stat = "cpu  100 5 50 800 40 0 5 0 7 0\ncpu0 1 1 1 1 1 1 1 1 0 0\n";
        assert_eq!(processor(stat), Some((160.0, 1000.0)));

        // A process can call itself anything.
        let own = "42 (ferrex) S 1 (x) ) S 1 42 42 0 -1 4194560 900 0 3 0 \
                   1500 500 200 300 20 0 9 0 1 1 1";
        assert_eq!(own_time(own), Some(25.0));

        let disks = "   8       0 sda 10 0 2048 5 20 0 4096 9 0 0 0\n \
                     253       1 dm-1 1 0 8 0 1 0 8 0 0 0 0\n";
        assert_eq!(moved(disks, (8, 0)), Some(512.0 * 6144.0));
        assert_eq!(moved(disks, (8, 1)), None);

        let mounts = "21 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
                      36 21 0:41 /ferrex /config rw - btrfs /dev/sdb rw\n\
                      40 21 0:50 / /media rw - virtiofs media rw\n";
        let below = |folder: &str| source(mounts, Path::new(folder));
        assert_eq!(below("/config/cache"), Some("/dev/sdb"));
        assert_eq!(below("/configuration"), Some("/dev/sda1"));
        assert_eq!(below("/media/films"), None);

        let net = "Inter-|   Receive  |  Transmit\n face |bytes\n    \
                   lo: 9 0 0 0 0 0 0 0 99 0 0 0 0 0 0 0\n  \
                   eth0: 7 0 0 0 0 0 0 0 1000 0 0 0 0 0 0 0\n\
                   docker0: 7 0 0 0 0 0 0 0 500 0 0 0 0 0 0 0\n";
        assert_eq!(sent(net), Some(1000.0));
    }

    #[test]
    fn a_container_counts_its_own_limit() {
        let machine = "MemTotal:       1000 kB\nMemFree: 1 kB\n\
                       MemAvailable:    600 kB\n";
        let kb = 1024.0;
        assert_eq!(
            memory(machine, "max\n", "", "5\n"),
            Some((400.0 * kb, 1000.0 * kb))
        );
        let stat = "anon 1\ninactive_file 51200\n";
        assert_eq!(
            memory(machine, "512000\n", stat, "153600\n"),
            Some((102_400.0, 512_000.0))
        );
    }

    #[test]
    fn a_console_gets_only_what_it_does_not_know() {
        let machine = Machine::default();
        let measured = |value: f32| Lane {
            id: "processor".into(),
            title: "Processor".into(),
            unit: Unit::Percent,
            most: None,
            values: vec![value],
            own: None,
        };
        for value in [1.0, 2.0, 3.0] {
            machine.keep(vec![measured(value)]);
        }
        let news = |after| {
            let news = machine.after(after, Utc::now());
            (news.last, news.lanes[0].values.clone())
        };
        assert_eq!(news(0), (3, vec![1.0, 2.0, 3.0]));
        assert_eq!(news(2), (3, vec![3.0]));
        assert_eq!(news(3), (3, vec![]));
        assert_eq!(news(900), (3, vec![1.0, 2.0, 3.0]), "after a restart");
    }
}
