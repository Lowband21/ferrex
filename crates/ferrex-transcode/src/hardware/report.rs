//! What a survey found, in words for whoever runs the server.

use super::{
    Examined, Outcome, Subject, Survey, Task,
    devices::{Found, Maker, Problem},
};
use std::fmt::{self, Display, Formatter};

impl Display for Survey {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.examined.iter().try_for_each(|one| one.fmt(f))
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

impl Display for Found {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let maker = match self.maker {
            Maker::Intel => "Intel",
            Maker::Amd => "AMD",
            Maker::Nvidia => "NVIDIA",
            Maker::Apple => "Apple",
        };
        match &self.name {
            Some(name) => f.write_str(name),
            None => write!(f, "{maker} graphics ({})", self.identity),
        }
    }
}

impl Examined {
    /// What keeps a graphics device from being used, and what to do about it.
    pub fn advice(&self) -> Option<String> {
        let Subject::Graphics(found) = &self.subject else {
            return None;
        };
        let works = |one: &super::Attempt| {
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
            None if self.attempts.iter().any(works) => return None,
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
    use crate::hardware::{Attempt, Route, devices::Device};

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
            (None, Some(Outcome::Speed(5.0)), None),
        ];
        for (problem, outcome, named) in cases {
            let attempts = outcome.map(|outcome| Attempt {
                task: Task::H264,
                route: Route::Software,
                outcome,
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
