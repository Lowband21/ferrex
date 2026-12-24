//! What a survey found, in words for whoever runs the server.

use super::{
    Attempt, Examined, FULL, Outcome, Pixels, Processor, Route, Routes, State,
    Subject, Survey, Task, Unit,
    devices::{Device, Found, Maker, Problem},
    streams,
};
use crate::tools::ToolError;
use ferrex_model::playback::conversion::ConverterStatus;
use std::fmt::{self, Display, Formatter};

impl Display for Survey {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.examined.iter().try_for_each(|one| one.fmt(f))?;
        if self.was_disturbed() {
            writeln!(
                f,
                "Other programs kept this machine busy. It may be faster than \
                 this."
            )?;
        }
        Ok(())
    }
}

impl Display for Examined {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &self.subject {
            Subject::Processor { threads } => {
                writeln!(f, "Processor with {threads} threads")?;
            }
            Subject::Graphics(found) => writeln!(f, "{found}")?,
        }
        if let Some(driver) = &self.driver {
            writeln!(f, "    {driver}")?;
        }
        if let Some(advice) = self.advice() {
            writeln!(f, "    {advice}")?;
        }
        for task in Task::ALL {
            let mut tried = self.attempts.iter().filter(|one| one.task == task);
            let best = tried.clone().filter_map(|one| match one.outcome {
                Outcome::Speed(speed) => Some(speed),
                _ => None,
            });
            let best = best.max_by(f64::total_cmp);
            let failed = tried.find_map(|one| match &one.outcome {
                Outcome::Failed(why) => Some(why),
                _ => None,
            });
            match (best, failed) {
                (Some(speed), _) => {
                    writeln!(f, "    {task:<18} {speed:.1} times film speed")?;
                }
                // Older graphics are like that.
                (None, Some(_)) if task == Task::Av1 => {
                    writeln!(f, "    {task:<18} decoded by the processor")?;
                }
                (None, Some(why)) => {
                    writeln!(f, "    {task:<18} does not work: {why}")?;
                }
                (None, None) => {}
            }
        }
        Ok(())
    }
}

impl Display for Task {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::H264 => "HD to H.264",
            Self::Hevc => "HD to HEVC",
            Self::Hdr => "4K HDR to 4K HDR",
            Self::Sdr => "4K HDR to HD SDR",
            Self::Interlaced => "interlaced HD",
            Self::Av1 => "HD from AV1",
        })
    }
}

impl Display for Maker {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Intel => "Intel",
            Self::Amd => "AMD",
            Self::Nvidia => "NVIDIA",
            Self::Apple => "Apple",
        })
    }
}

impl Display for Found {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &self.name {
            Some(name) => f.write_str(name),
            None => write!(f, "{} graphics ({})", self.maker, self.identity),
        }
    }
}

impl Routes {
    /// About how many films in HD this machine converts at the same time.
    pub fn room(&self) -> u32 {
        let Some(features) = self.0.features.get() else {
            return 0;
        };
        let state = self.state();
        let units = state.units.iter();
        let processor = Processor::of(units, features, self.0.threads);
        let film = Pixels {
            plain: false,
            ..Task::H264.pixels()
        };
        let room = |unit: &Unit| {
            let share = unit.share(features, processor, Task::H264, film)?;
            let films = (FULL / share / state.strain(&unit.route)) as u32;
            Some(match &unit.route {
                // Its cheaper cards refuse more.
                Route::Graphics(one)
                    if matches!(one.device, Device::Nvidia(_)) =>
                {
                    films.min(8)
                }
                _ => films,
            })
        };
        // It always manages one that is small enough.
        state.units.iter().filter_map(room).sum::<u32>().max(1)
    }

    /// What there is to convert with: graphics devices, the best first, and
    /// then the processor.
    pub fn converters(&self) -> Vec<ConverterStatus> {
        let state = self.state();
        if let Some(trouble) = &state.trouble {
            return vec![ConverterStatus {
                name: "Processor".into(),
                about: trouble.clone(),
                works: false,
                state: "off".into(),
                films: 0,
            }];
        }
        let examined = state.survey.iter().flat_map(|one| &one.examined);
        let examined = examined.collect::<Vec<_>>();
        let broken = examined.iter().filter_map(|one| {
            Some(ConverterStatus {
                name: one.name(),
                about: one.advice()?,
                works: false,
                state: "off".into(),
                films: 0,
            })
        });
        let units = state.units.iter().enumerate().map(|(n, unit)| {
            let about = examined.iter().find(|one| one.is_about(&unit.route));
            let status = ConverterStatus {
                name: about.map_or("Processor".into(), |one| one.name()),
                about: unit.abilities(),
                works: true,
                state: state.doing(unit, n == 0).into(),
                films: state.films(&unit.route),
            };
            (unit.route == Route::Software, status)
        });
        let (last, first): (Vec<_>, Vec<_>) =
            units.partition(|(processor, _)| *processor);
        let first = first.into_iter().map(|(_, one)| one);
        let last = last.into_iter().map(|(_, one)| one);
        first.chain(broken).chain(last).collect()
    }
}

impl State {
    /// Films whose picture is converted by this route now.
    fn films(&self, route: &Route) -> u32 {
        let running = self.busy.values().filter(|one| one.route == *route);
        streams(running) as u32
    }

    /// What a unit does now, in a few words.
    fn doing(&self, unit: &Unit, first: bool) -> &'static str {
        if self.films(&unit.route) > 0 {
            "in use"
        } else if !self.limits.convert {
            "off"
        } else if self.rests(&unit.route) {
            "rests after failures"
        } else if first {
            "ready"
        } else {
            "when nothing else fits"
        }
    }
}

impl Unit {
    /// `H.264, HEVC 10-bit, HDR to SDR · 1080p at 7.4×, 4K at 2.8×`.
    fn abilities(&self) -> String {
        let speed = |task| self.speeds.get(&task).copied();
        let hevc = match (speed(Task::Hdr), speed(Task::Hevc)) {
            (Some(_), _) => Some("HEVC 10-bit"),
            (None, Some(_)) => Some("HEVC"),
            (None, None) => None,
        };
        let tasks = [
            speed(Task::H264).map(|_| "H.264"),
            hevc,
            speed(Task::Sdr).map(|_| "HDR to SDR"),
            speed(Task::Interlaced).map(|_| "interlaced"),
        ];
        let tasks = tasks.into_iter().flatten().collect::<Vec<_>>();
        let tasks = if self.route == Route::Software {
            "Everything".to_owned()
        } else {
            tasks.join(", ")
        };
        let sizes = [
            ("1080p", speed(Task::H264)),
            ("4K", speed(Task::Hdr).or(speed(Task::Sdr))),
        ];
        let sizes = sizes.into_iter().filter_map(|(size, speed)| {
            let speed = speed?;
            let digits = usize::from(speed < 9.95);
            Some(format!("{size} at {speed:.digits$}×"))
        });
        let sizes = sizes.collect::<Vec<_>>().join(", ");
        if sizes.is_empty() {
            return tasks;
        }
        format!("{tasks} · {sizes}")
    }
}

impl Examined {
    pub(super) fn is_about(&self, route: &Route) -> bool {
        match (&self.subject, route) {
            (Subject::Processor { .. }, Route::Software) => true,
            (Subject::Graphics(found), Route::Graphics(one)) => {
                found.device == one.device
            }
            _ => false,
        }
    }

    /// What people would call it.
    fn name(&self) -> String {
        let Subject::Graphics(found) = &self.subject else {
            return "Processor".into();
        };
        // `Mesa Gallium driver 26.1 for AMD Radeon RX 6800 (radeonsi, …)`
        let card = self.driver.as_deref().and_then(|driver| {
            let (_, card) = driver.split_once(" for ")?;
            let card = card.split(" (").next()?;
            card.contains("Radeon").then(|| card.to_owned())
        });
        let name = found.name.clone().or(card);
        name.unwrap_or_else(|| format!("{} graphics", found.maker))
    }

    /// What keeps a graphics device from being used, and what to do about it.
    /// `None` for one that works or has yet to be tried.
    pub fn advice(&self) -> Option<String> {
        let Subject::Graphics(found) = &self.subject else {
            return None;
        };
        let works = |one: &Attempt| {
            matches!(one.outcome, Outcome::Speed(_) | Outcome::Started { .. })
        };
        Some(match &found.problem {
            Some(Problem::NotPassedOn { path }) => format!(
                "{} does not exist here. A container has to be given the \
                 device. Elsewhere its driver is not loaded.",
                path.display()
            ),
            Some(Problem::NoAccess { path, group }) => format!(
                "This account may not open {}. It has to be in the group {}.",
                path.display(),
                group_name(*group)
            ),
            None if self.attempts.is_empty() => return None,
            None if self.attempts.iter().any(works) => return None,
            None if self.attempts.iter().any(Attempt::was_fatal) => {
                "The server or the whole machine stopped while it was tried. \
                 It is left alone until its driver changes or hardware.json \
                 is deleted from the server's cache."
                    .to_owned()
            }
            None => match found.maker {
                Maker::Intel => {
                    "Its driver is missing or too old: intel-media-driver, or \
                     intel-media-va-driver-non-free on Debian and Ubuntu."
                }
                Maker::Amd => {
                    "Its driver is missing or too old: Mesa, or \
                     mesa-va-drivers on Debian and Ubuntu."
                }
                Maker::Nvidia => {
                    "NVIDIA's video libraries are missing or too old. A \
                     container needs the NVIDIA Container Toolkit with the \
                     driver capability \"video\"."
                }
                Maker::Apple => "FFmpeg cannot use its media engine.",
            }
            .to_owned(),
        })
    }
}

/// Why FFmpeg is of no use.
pub(super) fn trouble(error: &ToolError) -> String {
    match error {
        ToolError::TooOld { .. } => error.to_string(),
        ToolError::Start(error) => format!("FFmpeg did not start: {error}"),
        _ => format!("FFmpeg does not work: {error}"),
    }
}

/// A group of this system, or its number where that has no name.
fn group_name(number: u32) -> String {
    let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
    let mut groups = groups.lines().map(|line| line.split(':'));
    let name = groups.find_map(|mut parts| {
        let name = parts.next()?;
        (parts.nth(1)? == number.to_string()).then(|| name.to_owned())
    });
    name.unwrap_or_else(|| number.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hardware::{Colours, Graphics, survey::FATAL},
        tools::Tools,
    };
    use ferrex_model::playback::conversion::ConversionLimits;
    use std::sync::Arc;

    #[test]
    fn every_converter_says_what_it_can_do_or_what_it_lacks() {
        let routes = Routes::new(Tools::new("ffmpeg", "ffprobe"));
        let path = std::path::PathBuf::from("/dev/nvidia0");
        let amd = Device::Vaapi("/dev/dri/renderD128".into());
        let found = |device, maker, name: Option<&str>, problem| Examined {
            subject: Subject::Graphics(Found {
                device,
                maker,
                identity: String::new(),
                name: name.map(str::to_owned),
                screen: false,
                problem,
            }),
            driver: Some(
                "Mesa Gallium driver 26.1 for AMD Radeon RX 6800 (radeonsi)"
                    .into(),
            ),
            attempts: vec![Attempt {
                task: Task::H264,
                route: Route::Software,
                outcome: Outcome::Speed(15.2),
                disturbed: false,
            }],
        };
        let mut survey = Survey::default();
        survey.examined = vec![
            found(
                Device::Nvidia(0),
                Maker::Nvidia,
                Some("NVIDIA GeForce RTX 3060"),
                Some(Problem::NoAccess {
                    path,
                    group: 987_654,
                }),
            ),
            found(amd.clone(), Maker::Amd, None, None),
        ];
        let speeds = [(Task::H264, 15.2), (Task::Hdr, 2.75), (Task::Sdr, 3.1)];
        let card = Unit {
            route: Route::Graphics(Graphics {
                device: amd,
                low_power: false,
                colours: Colours::Processor,
                deinterlaces: false,
                av1: false,
            }),
            speeds: speeds.into(),
        };
        routes.state().units.insert(0, card);
        routes.state().survey = Some(Arc::new(survey));

        let rows = || {
            let rows = routes.converters().into_iter();
            rows.map(|one| (one.name, one.about, one.state))
                .collect::<Vec<_>>()
        };
        let row = |name: &str, about: &str, state: &str| {
            (name.to_owned(), about.to_owned(), state.to_owned())
        };
        let about = "H.264, HEVC 10-bit, HDR to SDR · 1080p at 15×, 4K at 2.8×";
        assert_eq!(
            rows(),
            [
                row("AMD Radeon RX 6800", about, "ready"),
                row(
                    "NVIDIA GeForce RTX 3060",
                    "This account may not open /dev/nvidia0. It has to be in \
                     the group 987654.",
                    "off"
                ),
                row("Processor", "Everything", "when nothing else fits"),
            ]
        );
        routes.limit(ConversionLimits {
            convert: false,
            ..ConversionLimits::default()
        });
        assert!(rows().iter().all(|(.., state)| state == "off"));
    }

    #[tokio::test]
    async fn a_server_without_ffmpeg_says_so() {
        let routes = Routes::new(Tools::new("/no/ffmpeg", "/no/ffprobe"));
        assert!(routes.features().await.is_err());
        let rows = routes.converters();
        let [row] = &rows[..] else { panic!("{rows:?}") };
        assert!(!row.works);
        assert!(row.about.starts_with("FFmpeg did not start: "), "{row:?}");
        assert_eq!(routes.room(), 0);
    }

    #[test]
    fn what_keeps_a_device_from_being_used_is_named() {
        let path = std::path::PathBuf::from("/dev/dri/renderD128");
        // Without a name on any machine.
        let group = 987_654;
        let cases = [
            (
                Some(Problem::NotPassedOn { path: path.clone() }),
                None,
                Some("/dev/dri/renderD128 does not exist here"),
            ),
            (
                Some(Problem::NoAccess { path, group }),
                None,
                Some("in the group 987654"),
            ),
            (
                None,
                Some(Outcome::Failed("no such driver".into())),
                Some("intel-media-driver"),
            ),
            (
                None,
                Some(Outcome::Failed(FATAL.into())),
                Some("hardware.json"),
            ),
            (None, Some(Outcome::Speed(5.0)), None),
            (None, None, None),
        ];
        for (problem, outcome, named) in cases {
            let attempts = outcome.map(|outcome| Attempt {
                task: Task::H264,
                route: Route::Software,
                outcome,
                disturbed: false,
            });
            let examined = Examined {
                subject: Subject::Graphics(Found {
                    device: Device::Vaapi("/dev/dri/renderD128".into()),
                    maker: Maker::Intel,
                    identity: "renderD128 0000:00:02.0 8086:3e92".into(),
                    name: None,
                    screen: false,
                    problem,
                }),
                driver: None,
                attempts: attempts.into_iter().collect(),
            };
            let advice = examined.advice();
            match named {
                Some(named) => assert!(
                    advice.as_ref().is_some_and(|text| text.contains(named)),
                    "{advice:?}"
                ),
                None => assert_eq!(advice, None),
            }
        }
    }
}
