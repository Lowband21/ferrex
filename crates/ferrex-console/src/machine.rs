//! What the machine under the server is doing.

use crate::clock::Clock;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Where the measurements are. `?after=` names the last one already known.
pub const MACHINE: &str = "/api/v1/admin/machine";
/// How many measurements a lane keeps, which are fifteen minutes.
pub const KEPT: usize = 450;

/// Measurements that a console does not know yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurements {
    /// The number of the last one. It starts anew with the server.
    pub last: u64,
    /// When the server started, to notice that the numbers start anew.
    pub started_at: String,
    /// The time between two of them, in milliseconds.
    pub every_ms: u64,
    /// One lane for each thing that this machine can measure.
    pub lanes: Vec<Lane>,
}

/// One thing that is measured again and again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lane {
    /// Its name, which stays the same.
    pub id: String,
    /// What to call it.
    pub title: String,
    /// What the values count.
    pub unit: Unit,
    /// The most there can be, if there is such a thing.
    pub most: Option<f64>,
    /// The values, the latest last. Shorter than the others if the server
    /// has not measured it for as long.
    pub values: Vec<f32>,
    /// The latest value of Ferrex alone, where that can be told apart.
    pub own: Option<f64>,
}

/// What values count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// Parts of a hundred.
    Percent,
    /// Bytes that are in use.
    Bytes,
    /// Bytes that move in a second.
    BytesPerSecond,
    /// Bits that move in a second, as networks are measured.
    BitsPerSecond,
    /// Something a newer server knows.
    #[serde(other)]
    Unknown,
}

/// The measurements that a console has collected.
#[derive(Debug, Clone, Default)]
pub struct Machine {
    last: u64,
    started_at: String,
    every_ms: u64,
    lanes: Vec<(Lane, VecDeque<f32>)>,
}

/// One lane, ready to be drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Samples {
    /// What was measured.
    pub lane: Lane,
    /// From 0 to 1, the latest last.
    pub samples: Vec<f32>,
    /// The value that 1 stands for.
    pub top: f32,
    /// The latest value.
    pub now: f64,
    /// The time between two of them, in milliseconds.
    pub every_ms: i64,
}

impl Samples {
    /// `41% at 19:42:10`, for the value at a place.
    pub fn say(&self, at: usize, clock: &Clock) -> String {
        let last = self.samples.len().saturating_sub(1);
        let at = at.min(last);
        let share = self.samples.get(at).copied().unwrap_or(0.0);
        let value = self.lane.say(f64::from(self.top * share));
        let ago = (last - at) as i64 * self.every_ms;
        let then = Clock::new(clock.now_ms() - ago, clock.ahead_minutes());
        format!("{value} at {}", then.exact(&then.written()))
    }
}

impl Machine {
    /// The number to ask with, so that only news comes back.
    pub fn after(&self) -> u64 {
        self.last
    }

    /// The time between two measurements, in milliseconds.
    pub fn every_ms(&self) -> i64 {
        i64::try_from(self.every_ms).unwrap_or(0)
    }

    /// Adds news to what is known.
    pub fn show(&mut self, news: Measurements) {
        if news.started_at != self.started_at {
            *self = Self {
                started_at: news.started_at,
                ..Self::default()
            };
        }
        self.last = news.last;
        self.every_ms = news.every_ms;
        let known = std::mem::take(&mut self.lanes);
        self.lanes = news
            .lanes
            .into_iter()
            .map(|mut lane| {
                let values = std::mem::take(&mut lane.values);
                let mut all = known
                    .iter()
                    .find(|(one, _)| one.id == lane.id)
                    .map(|(_, all)| all.clone())
                    .unwrap_or_default();
                all.extend(values);
                let extra = all.len().saturating_sub(KEPT);
                all.drain(..extra);
                (lane, all)
            })
            .collect();
    }

    /// All lanes as shares of the most that a drawing has room for.
    pub fn samples(&self) -> Vec<Samples> {
        let lanes = self.lanes().map(|(lane, values)| {
            let top = lane.top(values);
            Samples {
                lane: lane.clone(),
                samples: values
                    .iter()
                    .map(|value| (value / top).clamp(0.0, 1.0))
                    .collect(),
                top,
                now: values.back().copied().unwrap_or(0.0).into(),
                every_ms: self.every_ms(),
            }
        });
        lanes.collect()
    }

    /// The lanes with all values that are known, the latest last.
    pub fn lanes(&self) -> impl Iterator<Item = (&Lane, &VecDeque<f32>)> {
        self.lanes.iter().map(|(lane, values)| (lane, values))
    }
}

impl Lane {
    /// The largest value that a drawing has to have room for.
    pub fn top(&self, values: &VecDeque<f32>) -> f32 {
        match (self.unit, self.most) {
            (Unit::Percent, _) => 100.0,
            (_, Some(most)) => most as f32,
            _ => {
                let highest = values.iter().copied().fold(0.0, f32::max);
                // A quiet network must not look like a busy one.
                let floor = match self.unit {
                    Unit::BitsPerSecond => 10e6,
                    _ => 1e6,
                };
                f32::max(highest * 1.15, floor)
            }
        }
    }

    /// A value of this lane for people to read.
    pub fn say(&self, value: f64) -> String {
        match (self.unit, self.most) {
            (Unit::Bytes, Some(most)) => {
                let gigabytes = |bytes: f64| bytes / f64::from(1 << 30);
                let (now, all) = (gigabytes(value), gigabytes(most));
                format!("{now:.1} of {all:.0} GB")
            }
            (Unit::Percent, _) => format!("{value:.0}%"),
            (Unit::Bytes, None) => scaled(value, 1024.0, "B"),
            (Unit::BytesPerSecond, _) => scaled(value, 1000.0, "B/s"),
            (Unit::BitsPerSecond, _) => scaled(value, 1000.0, "b/s"),
            (Unit::Unknown, _) => format!("{value:.0}"),
        }
    }
}

/// `74 Mb/s`, `1.2 GB/s` or `0 B/s`.
pub fn scaled(value: f64, step: f64, unit: &str) -> String {
    let mut value = value.max(0.0);
    let mut prefix = "";
    for next in ["k", "M", "G", "T"] {
        // What would be written as 1000 belongs to the next unit.
        if value < step - 0.5 {
            break;
        }
        value /= step;
        prefix = next;
    }
    let digits = usize::from(value < 9.95 && !prefix.is_empty());
    format!("{value:.digits$} {prefix}{unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn news(last: u64, started: &str, values: &[f32]) -> Measurements {
        Measurements {
            last,
            started_at: started.into(),
            every_ms: 2_000,
            lanes: vec![Lane {
                id: "processor".into(),
                title: "Processor".into(),
                unit: Unit::Percent,
                most: None,
                values: values.to_vec(),
                own: None,
            }],
        }
    }

    fn values(machine: &Machine) -> Vec<f32> {
        machine
            .lanes()
            .flat_map(|(_, all)| all.iter().copied())
            .collect()
    }

    #[test]
    fn news_is_added_until_the_server_starts_anew() {
        let mut machine = Machine::default();
        machine.show(news(2, "monday", &[1.0, 2.0]));
        machine.show(news(3, "monday", &[3.0]));
        assert_eq!(
            (machine.after(), values(&machine)),
            (3, vec![1.0, 2.0, 3.0])
        );
        machine.show(news(1, "tuesday", &[9.0]));
        assert_eq!((machine.after(), values(&machine)), (1, vec![9.0]));
        machine.show(news(2, "tuesday", &[0.5; KEPT]));
        assert_eq!(values(&machine).len(), KEPT);
    }

    #[test]
    fn a_place_in_the_drawing_tells_its_value_and_time() {
        let mut machine = Machine::default();
        machine.show(news(3, "monday", &[10.0, 41.0, 12.0]));
        let samples = machine.samples().remove(0);
        // 25 December 2026, 19:58:00.
        let clock = Clock::new(1_798_225_080_000, 60);
        assert_eq!(samples.say(1, &clock), "41% at 19:57:58");
        assert_eq!(samples.say(99, &clock), "12% at 19:58:00");
    }

    #[test]
    fn values_are_short_enough_to_read_at_a_glance() {
        let said = [0.0, 950.0, 999.7, 1_500.0, 74e6, 9.96e6, 1.2e9]
            .map(|value| scaled(value, 1000.0, "b/s"));
        let wanted = [
            "0 b/s", "950 b/s", "1.0 kb/s", "1.5 kb/s", "74 Mb/s", "10 Mb/s",
            "1.2 Gb/s",
        ];
        assert_eq!(said, wanted);
        let mut lane = news(1, "", &[]).lanes.remove(0);
        lane.unit = Unit::Bytes;
        lane.most = Some(10.0 * f64::from(1 << 30));
        assert_eq!(lane.say(5.1 * f64::from(1 << 30)), "5.1 of 10 GB");
    }
}
