//! What was watched, and how much of it.

use crate::clock::{Clock, count, many};
use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Everything that was watched, the latest first. `before`, `person` and
/// `title` narrow it down.
pub const HISTORY: &str = "/api/v1/admin/viewing";
/// What it adds up to. `days` says how far to go back, and `ahead` how many
/// minutes the place of the reader is ahead of UTC.
pub const STATISTICS: &str = "/api/v1/admin/viewing/statistics";
/// How many viewings one answer has.
pub const PAGE: usize = 100;

/// A part of the history.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    /// The viewings.
    pub viewings: Vec<Viewing>,
    /// Whether there are older ones.
    pub more: bool,
}

/// One time that somebody watched something.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Viewing {
    /// Its id.
    pub id: String,
    /// Who it was.
    pub person: String,
    /// What it was watched on.
    pub device: Option<String>,
    /// The kind of device.
    pub platform: Option<String>,
    /// The film or series.
    pub title: String,
    /// `S01E04` of a series.
    pub episode: Option<String>,
    /// When it began.
    pub started_at: String,
    /// When it ended, or was seen last.
    pub ended_at: String,
    /// How long it really played.
    pub seconds: f64,
    /// How far they got, from 0 to 1.
    pub done: Option<f32>,
    /// How it was sent.
    pub plays: String,
    /// Whether the picture was converted.
    pub converted: bool,
    /// Why it was not the original.
    pub why: Option<String>,
}

/// What the viewings of some time add up to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Statistics {
    /// How many days they go back.
    pub days: u32,
    /// Each day that anything was watched, the earliest first.
    pub by_day: Vec<Day>,
    /// Each hour of the week that anything was watched.
    pub by_hour: Vec<Hour>,
    /// Who watched the most.
    pub people: Vec<Counted>,
    /// What was watched the most.
    pub titles: Vec<Counted>,
    /// On which devices the most was watched.
    pub devices: Vec<Counted>,
    /// How it was sent, and why not as it is.
    pub reasons: Vec<Counted>,
}

/// One day, in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Day {
    /// As in `2026-12-25`.
    pub day: String,
    /// Played without converting the picture.
    pub original: f64,
    /// With a converted picture.
    pub converted: f64,
}

/// One hour of the week, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hour {
    /// From 1 for Monday to 7 for Sunday.
    pub weekday: u8,
    /// From 0 to 23.
    pub hour: u8,
    /// How much was watched.
    pub seconds: f64,
}

/// Something that was counted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Counted {
    /// Its name.
    pub name: String,
    /// How long it was watched.
    pub seconds: f64,
    /// How many times.
    pub times: u64,
}

impl Viewing {
    /// The title, with the episode of a series.
    pub fn name(&self) -> String {
        match &self.episode {
            Some(episode) => format!("{} {episode}", self.title),
            None => self.title.clone(),
        }
    }
}

/// `4 minutes`, `3 h 20 min` or `124 hours`.
pub fn length(seconds: f64) -> String {
    let minutes = (seconds.max(0.0) / 60.0).round() as u64;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => many(minutes, "minute", "minutes"),
        (hours, _) if hours >= 24 => format!("{} hours", count(hours)),
        (hours, 0) => many(hours, "hour", "hours"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// A day or a week in the chart, as shares of the busiest one.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// `25 December: 3 h 20 min, 1 hour of it converted`.
    pub words: String,
    /// Its day, or the first of its week.
    pub day: String,
    /// Played without converting the picture, from 0 to 1.
    pub original: f32,
    /// With a converted picture, from 0 to 1.
    pub converted: f32,
}

/// More days than this are shown as weeks.
const MOST_DAYS: u32 = 92;

impl Statistics {
    /// Every day of the time, also those when nothing was watched. The last
    /// one is today.
    pub fn bars(&self, clock: &Clock) -> Vec<Bar> {
        let step = if self.days > MOST_DAYS { 7 } else { 1 };
        let today = clock.today();
        let count = u64::from(self.days.max(1).div_ceil(step));
        let step = u64::from(step);
        let first = today - Days::new(count * step - 1);
        let mut sums: BTreeMap<u64, (f64, f64)> = BTreeMap::new();
        for day in &self.by_day {
            let Ok(date) = day.day.parse::<NaiveDate>() else {
                continue;
            };
            let Ok(after) = u64::try_from((date - first).num_days()) else {
                continue;
            };
            let sum = sums.entry(after / step).or_default();
            sum.0 += day.original;
            sum.1 += day.converted;
        }
        let most = sums.values().map(|(a, b)| a + b).fold(0.0, f64::max);
        let share = |seconds: f64| {
            if most > 0.0 {
                (seconds / most) as f32
            } else {
                0.0
            }
        };
        (0..count)
            .map(|at| {
                let day = clock.say_day(first + Days::new(at * step));
                let (original, converted) =
                    sums.get(&at).copied().unwrap_or_default();
                let when = if step == 1 {
                    day.clone()
                } else {
                    format!("Week from {day}")
                };
                let words = match (original + converted, converted) {
                    (all, _) if all < 30.0 => format!("{when}: nothing"),
                    (all, part) if part < 30.0 => {
                        format!("{when}: {}", length(all))
                    }
                    (all, part) => format!(
                        "{when}: {}, {} of it converted",
                        length(all),
                        length(part)
                    ),
                };
                Bar {
                    words,
                    day,
                    original: share(original),
                    converted: share(converted),
                }
            })
            .collect()
    }

    /// All of it together, in seconds.
    pub fn seconds(&self) -> f64 {
        self.by_day
            .iter()
            .map(|day| day.original + day.converted)
            .sum()
    }

    /// How much of it had a converted picture, from 0 to 1.
    pub fn converted(&self) -> Option<f64> {
        let all = self.seconds();
        let converted: f64 = self.by_day.iter().map(|day| day.converted).sum();
        (all > 0.0).then(|| converted / all)
    }

    /// `124 hours by 5 people in 30 days`.
    pub fn summary(&self) -> String {
        if self.seconds() < 60.0 {
            return format!("Nothing was watched in {} days", self.days);
        }
        format!(
            "{} by {} in {} days",
            length(self.seconds()),
            many(self.people.len() as u64, "person", "people"),
            self.days
        )
    }

    /// The hours of the week as rows for the days, each from 0 to 1.
    pub fn week(&self) -> [[f32; 24]; 7] {
        let mut week = [[0.0_f32; 24]; 7];
        let most = self.by_hour.iter().map(|one| one.seconds);
        let most = most.fold(0.0, f64::max).max(1.0);
        for one in &self.by_hour {
            let day = usize::from(one.weekday.saturating_sub(1));
            let place = week
                .get_mut(day)
                .and_then(|d| d.get_mut(usize::from(one.hour)));
            if let Some(place) = place {
                *place = (one.seconds / most) as f32;
            }
        }
        week
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_times_are_said_shortly() {
        assert_eq!(length(20.0), "0 minutes");
        assert_eq!(length(61.0), "1 minute");
        assert_eq!(length(3.0 * 3_600.0 + 1_200.0), "3 h 20 min");
        assert_eq!(length(7_200.0), "2 hours");
        assert_eq!(length(1_240.0 * 3_600.0), "1,240 hours");
    }

    #[test]
    fn every_day_has_its_place_also_the_empty_ones() {
        // Friday, 25 December 2026, in a place one hour ahead of UTC.
        let clock = Clock::new(1_798_225_080_000, 60);
        let day = |day: &str, original, converted| Day {
            day: day.into(),
            original,
            converted,
        };
        let mut statistics = Statistics {
            days: 3,
            by_day: vec![
                day("2026-12-23", 3_600.0, 0.0),
                day("2026-12-25", 3_600.0, 3_600.0),
            ],
            ..Statistics::default()
        };
        let bars = statistics.bars(&clock);
        let words: Vec<_> = bars.iter().map(|bar| &*bar.words).collect();
        assert_eq!(
            words,
            [
                "23 December: 1 hour",
                "24 December: nothing",
                "25 December: 2 hours, 1 hour of it converted",
            ]
        );
        assert_eq!((bars[0].original, bars[2].converted), (0.5, 0.5));
        statistics.days = 365;
        assert_eq!(statistics.bars(&clock).len(), 53);
    }

    #[test]
    fn the_week_has_its_busiest_hour_at_the_top() {
        let hour = |weekday, hour, seconds| Hour {
            weekday,
            hour,
            seconds,
        };
        let statistics = Statistics {
            days: 7,
            by_hour: vec![hour(5, 20, 7_200.0), hour(7, 9, 1_800.0)],
            by_day: vec![Day {
                day: "2026-12-25".into(),
                original: 5_400.0,
                converted: 3_600.0,
            }],
            ..Statistics::default()
        };
        let week = statistics.week();
        assert_eq!((week[4][20], week[6][9], week[0][0]), (1.0, 0.25, 0.0));
        assert_eq!(statistics.converted(), Some(0.4));
        assert_eq!(
            Statistics {
                days: 7,
                ..Default::default()
            }
            .summary(),
            "Nothing was watched in 7 days"
        );
    }
}
