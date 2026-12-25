//! The last 24 hours of a server at a glance.

use crate::clock::{Clock, count};
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};

/// Where the server tells what it did in the last 24 hours.
pub const DAY: &str = "/api/v1/admin/day";

const HOURS: i64 = 24;
/// So many marks for scans that came to the same are enough.
const MARKS: u32 = 200;

/// What the server did in the last 24 hours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    /// Everything that took some time, in any order.
    pub done: Vec<Work>,
}

/// Something that the server did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    /// What kind of work it was.
    pub kind: Kind,
    /// What it was about, such as `Films`.
    pub about: String,
    /// When it began.
    pub began: String,
    /// When it ended, unless it still goes on.
    pub ended: Option<String>,
    /// Whether it failed.
    pub failed: bool,
    /// How many there were in this time, one after the other, that came to
    /// the same.
    pub times: u32,
}

/// A kind of work, with a line of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A library was looked through.
    Scan,
    /// Somebody watched something that had to be converted.
    Conversion,
    /// The server cleaned up after itself.
    Upkeep,
    /// A backup was made.
    Backup,
    /// Something a newer server knows.
    #[serde(other)]
    Other,
}

/// A mark on a line. Places are shares of the whole day.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    /// Where it begins, from 0 to 1.
    pub start: f32,
    /// How long it is.
    pub length: f32,
    /// How it went.
    pub went: Went,
    /// What to say about it.
    pub words: String,
}

/// How something went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Went {
    /// Well.
    Well,
    /// It failed.
    Failed,
    /// It still goes on.
    GoesOn,
}

impl Kind {
    /// The lines from top to bottom.
    pub const ALL: [Self; 4] =
        [Self::Scan, Self::Conversion, Self::Upkeep, Self::Backup];

    /// What to call its line.
    pub fn title(self) -> &'static str {
        match self {
            Self::Scan => "Scans",
            Self::Conversion => "Conversion",
            Self::Upkeep => "Upkeep",
            Self::Backup => "Backup",
            Self::Other => "Other",
        }
    }
}

impl Day {
    /// `1 failed`, if anything did.
    pub fn failures(&self) -> Option<String> {
        let failed = self.done.iter().filter(|one| one.failed).count();
        (failed > 0).then(|| format!("{} failed", count(failed as u64)))
    }

    /// The marks on the line of one kind of work.
    pub fn marks(&self, kind: Kind, clock: &Clock) -> Vec<Mark> {
        let work = self.done.iter().filter(|one| one.kind == kind);
        let mut marks: Vec<_> = work.flat_map(|one| one.marks(clock)).collect();
        // What failed must not lie below anything else.
        marks.sort_by_key(|mark| mark.went == Went::Failed);
        marks
    }
}

/// The times below the lines: the beginning, each quarter, and now.
pub fn times(clock: &Clock) -> [String; 5] {
    let quarter = |back: i64| {
        let then = clock.now_ms() - back * HOURS * 3_600_000 / 4;
        let then = Clock::new(then, clock.ahead_minutes());
        clock
            .read(&then.written())
            .map_or_else(String::new, |then| then.format("%H:%M").to_string())
    };
    [quarter(4), quarter(3), quarter(2), quarter(1), "Now".into()]
}

impl Work {
    fn marks(&self, clock: &Clock) -> Vec<Mark> {
        let day = TimeDelta::hours(HOURS).num_milliseconds() as f64;
        let place = |time: &str| {
            let ago = clock.now_ms() - clock.read(time)?.timestamp_millis();
            Some((1.0 - ago as f64 / day).clamp(0.0, 1.0) as f32)
        };
        let Some(start) = place(&self.began) else {
            return Vec::new();
        };
        let end = self.ended.as_deref().and_then(place).unwrap_or(1.0);
        let went = match (&self.ended, self.failed) {
            (_, true) => Went::Failed,
            (None, _) => Went::GoesOn,
            (Some(_), false) => Went::Well,
        };
        let mark = |start: f32, length: f32| Mark {
            start,
            length,
            went,
            words: self.say(clock),
        };
        if self.times <= 1 {
            return vec![mark(start, (end - start).max(0.0))];
        }
        // They came at regular times, and none of them took long.
        let gaps = self.times.min(MARKS) - 1;
        let step = (end - start) / gaps as f32;
        (0..=gaps)
            .map(|at| mark(start + step * at as f32, 0.0))
            .collect()
    }

    /// `Films, 19:40 to 19:44`.
    fn say(&self, clock: &Clock) -> String {
        let time = |time: &str| match clock.read(time) {
            Some(time) => time.format("%H:%M").to_string(),
            None => String::new(),
        };
        let began = time(&self.began);
        let when = match &self.ended {
            None => format!("since {began}"),
            Some(ended) if time(ended) == began => began,
            Some(ended) => format!("{began} to {}", time(ended)),
        };
        let failed = if self.failed { ", failed" } else { "" };
        match self.times {
            0 | 1 => format!("{}, {when}{failed}", self.about),
            some => {
                format!(
                    "{}, {} times, {when}{failed}",
                    self.about,
                    count(some.into())
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_has_its_place_in_the_day() {
        // Friday, 25 December 2026, 19:58 in a place one hour ahead of UTC.
        let clock = Clock::new(1_798_225_080_000, 60);
        let work = |kind, began: &str, ended: Option<&str>| Work {
            kind,
            about: "Films".into(),
            began: began.into(),
            ended: ended.map(String::from),
            failed: false,
            times: 1,
        };
        let noon = "2026-12-25T06:58:00Z";
        let later = "2026-12-25T12:58:00Z";
        let regular = Work {
            times: 5,
            ..work(Kind::Scan, noon, Some(later))
        };
        let day = Day {
            done: vec![
                Work {
                    failed: true,
                    ..work(Kind::Backup, noon, Some(noon))
                },
                regular,
                work(Kind::Scan, later, None),
                // Longer ago than this picture reaches.
                work(Kind::Conversion, "2026-12-24T10:00:00Z", Some(noon)),
            ],
        };
        assert_eq!(day.failures().as_deref(), Some("1 failed"));
        let scans = day.marks(Kind::Scan, &clock);
        let starts: Vec<_> = scans.iter().map(|mark| mark.start).collect();
        assert_eq!(starts, [0.5, 0.5625, 0.625, 0.6875, 0.75, 0.75]);
        assert_eq!(scans[0].words, "Films, 5 times, 07:58 to 13:58");
        let last = &scans[5];
        assert_eq!((last.length, last.went), (0.25, Went::GoesOn));
        assert_eq!(last.words, "Films, since 13:58");
        let backup = day.marks(Kind::Backup, &clock);
        assert_eq!(backup[0].words, "Films, 07:58, failed");
        let long = &day.marks(Kind::Conversion, &clock)[0];
        assert_eq!((long.start, long.length), (0.0, 0.5));
        assert_eq!(times(&clock), ["19:58", "01:58", "07:58", "13:58", "Now"]);
    }
}
