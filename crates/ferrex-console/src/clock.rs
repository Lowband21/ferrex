//! Times as people say them.
//!
//! This crate has no clock of its own: the desktop and the browser each know
//! the time in their own way and pass it in.

use chrono::{
    DateTime, Datelike, FixedOffset, NaiveDate, NaiveTime, Offset,
    SecondsFormat, TimeDelta, Utc,
};

/// What time it is, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    now: DateTime<FixedOffset>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            now: DateTime::<Utc>::UNIX_EPOCH.fixed_offset(),
        }
    }
}

impl Clock {
    /// From milliseconds since 1970 and the minutes that the place is ahead
    /// of UTC.
    pub fn new(now_ms: i64, ahead_minutes: i32) -> Self {
        let now = DateTime::from_timestamp_millis(now_ms).unwrap_or_default();
        let zone = FixedOffset::east_opt(ahead_minutes * 60);
        let zone = zone.unwrap_or_else(|| Utc.fix());
        Self {
            now: now.with_timezone(&zone),
        }
    }

    /// Milliseconds since 1970.
    pub fn now_ms(&self) -> i64 {
        self.now.timestamp_millis()
    }

    /// The minutes that this place is ahead of UTC.
    pub fn ahead_minutes(&self) -> i32 {
        self.now.offset().local_minus_utc() / 60
    }

    /// The time as the server would write it.
    pub fn written(&self) -> String {
        self.now.to_rfc3339()
    }

    /// A time from the server, in this place.
    pub fn read(&self, time: &str) -> Option<DateTime<FixedOffset>> {
        let time = DateTime::parse_from_rfc3339(time).ok()?;
        Some(time.with_timezone(self.now.offset()))
    }

    /// `19:42` today, `yesterday 19:42`, `Monday 19:42` in the last week, and
    /// otherwise `3 December` with the year if it is another one.
    pub fn say(&self, time: &str) -> String {
        let Some(time) = self.read(time) else {
            return time.to_owned();
        };
        let clock = time.format("%H:%M");
        match self.days_since(time.date_naive()) {
            0 => clock.to_string(),
            1 => format!("yesterday {clock}"),
            2..=6 => format!("{} {clock}", time.format("%A")),
            _ => self.say_day(time.date_naive()),
        }
    }

    /// A time to come: `at 04:00` today, `tomorrow at 04:00`, or its day.
    pub fn say_next(&self, time: &str) -> String {
        let Some(time) = self.read(time) else {
            return time.to_owned();
        };
        let clock = time.format("%H:%M");
        match -self.days_since(time.date_naive()) {
            0 => format!("at {clock}"),
            1 => format!("tomorrow at {clock}"),
            _ => format!("on {} at {clock}", self.say_day(time.date_naive())),
        }
    }

    /// The same in the middle of a sentence: `since 19:42`,
    /// `since 3 December`.
    pub fn since(&self, time: &str) -> String {
        format!("since {}", self.say(time))
    }

    /// `19:58:02`, for lines that follow each other closely.
    pub fn exact(&self, time: &str) -> String {
        self.read(time).map_or_else(
            || time.to_owned(),
            |time| time.format("%H:%M:%S").to_string(),
        )
    }

    /// How long ago it was: `just now`, `5 minutes ago`, `3 days ago`.
    pub fn ago(&self, time: &str) -> String {
        let Some(time) = self.read(time) else {
            return time.to_owned();
        };
        let seconds = (self.now - time).num_seconds();
        if seconds < 60 {
            return "just now".into();
        }
        format!("{} ago", lasting(seconds.unsigned_abs()))
    }

    /// The day it is here.
    pub fn today(&self) -> NaiveDate {
        self.now.date_naive()
    }

    /// The end of a day here, as the server reads it.
    pub fn end_of(&self, day: NaiveDate) -> Option<String> {
        let end = day.succ_opt()?.and_time(NaiveTime::MIN);
        let end = end.and_local_timezone(*self.now.offset()).single()?;
        Some(end.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true))
    }

    /// The day that ends then. The clocks may have changed by that time, so
    /// it does not have to be midnight.
    pub fn day_until(&self, time: &str) -> Option<NaiveDate> {
        Some((self.read(time)? - TimeDelta::hours(2)).date_naive())
    }

    fn days_since(&self, day: NaiveDate) -> i64 {
        (self.now.date_naive() - day).num_days()
    }

    /// `3 December`, with the year if it is another one.
    pub fn say_day(&self, day: NaiveDate) -> String {
        let year = if day.year() == self.now.year() {
            ""
        } else {
            " %Y"
        };
        day.format(&format!("%-d %B{year}")).to_string()
    }
}

/// The largest unit that fits: `45 seconds`, `1 minute`, `3 days`.
pub fn lasting(seconds: u64) -> String {
    let units = [("day", 86_400), ("hour", 3_600), ("minute", 60)];
    let (name, count) = units
        .into_iter()
        .find(|(_, length)| seconds >= *length)
        .map_or(("second", seconds), |(name, l)| (name, seconds / l));
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {name}{plural}")
}

/// A place in a film or how long it is: `1:57` in hours and minutes, or
/// `0:42:10` where seconds matter.
pub fn position(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    let (hours, minutes) = (seconds / 3_600, seconds / 60 % 60);
    format!("{hours}:{minutes:02}:{:02}", seconds % 60)
}

/// `12,340`, since long numbers are hard to read otherwise.
pub fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `1 film`, `3,412 films`.
pub fn many(number: u64, one: &str, more: &str) -> String {
    format!("{} {}", count(number), if number == 1 { one } else { more })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Friday, 25 December 2026, 01:30 in a place two hours ahead of UTC.
    fn clock() -> Clock {
        Clock::new(1_798_155_000_000, 120)
    }

    #[test]
    fn times_are_said_the_shortest_way_that_is_clear() {
        let said = [
            ("2026-12-24T23:05:00Z", "01:05"),
            ("2026-12-24T17:42:00Z", "yesterday 19:42"),
            ("2026-12-21T10:00:00Z", "Monday 12:00"),
            ("2026-12-03T10:00:00Z", "3 December"),
            ("2025-01-09T10:00:00Z", "9 January 2025"),
            ("nonsense", "nonsense"),
        ];
        for (time, words) in said {
            assert_eq!(clock().say(time), words);
        }
    }

    #[test]
    fn what_is_to_come_is_said_differently() {
        let next = |time| clock().say_next(time);
        assert_eq!(next("2026-12-25T02:00:00Z"), "at 04:00");
        assert_eq!(next("2026-12-26T02:00:00Z"), "tomorrow at 04:00");
        assert_eq!(next("2026-12-31T02:00:00Z"), "on 31 December at 04:00");
    }

    #[test]
    fn what_was_long_ago_is_rounded() {
        assert_eq!(clock().ago("2026-12-24T23:29:30Z"), "just now");
        assert_eq!(clock().ago("2026-12-24T23:28:00Z"), "2 minutes ago");
        assert_eq!(clock().ago("2026-12-15T23:28:00Z"), "9 days ago");
        assert_eq!(lasting(59), "59 seconds");
        assert_eq!(lasting(3_600), "1 hour");
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!(many(3_412, "title", "titles"), "3,412 titles");
        assert_eq!(many(1, "title", "titles"), "1 title");
        assert_eq!(count(1_000_000), "1,000,000");
        assert_eq!(position(7_020.4), "1:57:00");
    }
}
