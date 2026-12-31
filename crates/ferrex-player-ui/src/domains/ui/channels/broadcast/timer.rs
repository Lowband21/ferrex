//! Editable wall clock for a desktop timer. Keep incomplete values visible
//! while typing, but never submit the previous times after an invalid edit.
use super::{DAY, Draft, Schedule};
use chrono::{
    DateTime, Local, LocalResult, NaiveDate, NaiveTime, Offset, TimeZone,
};

/// Only the repeated part of the local clock has a second valid instant.
pub(super) fn alternate(at: i64) -> Option<i64> {
    let local = DateTime::from_timestamp(at, 0)?.with_timezone(&Local);
    match Local.from_local_datetime(&local.naive_local()) {
        LocalResult::Ambiguous(first, second) if at == first.timestamp() => {
            Some(second.timestamp())
        }
        LocalResult::Ambiguous(first, _) => Some(first.timestamp()),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub enum TimerField {
    Date,
    Start,
    Minutes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Fields {
    pub date: String,
    pub time: String,
    pub minutes: String,
}

impl Fields {
    pub fn at(start: i64, end: i64) -> Self {
        let local = DateTime::from_timestamp(start, 0)
            .map(|date| date.with_timezone(&Local));
        Self {
            date: local
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_default(),
            time: local
                .map(|d| d.format("%H:%M").to_string())
                .unwrap_or_default(),
            minutes: (end.saturating_sub(start) / 60).to_string(),
        }
    }

    fn times(
        &self,
        zone: &impl TimeZone,
        previous: Option<i64>,
    ) -> Result<(i64, i64), &'static str> {
        let day = NaiveDate::parse_from_str(&self.date, "%Y-%m-%d")
            .map_err(|_| "Enter a date in YYYY-MM-DD format.")?;
        let time = NaiveTime::parse_from_str(&self.time, "%H:%M")
            .map_err(|_| "Enter a start time between 00:00 and 23:59.")?;
        let minutes = self
            .minutes
            .parse::<i64>()
            .ok()
            .filter(|n| (1..=DAY / 60).contains(n))
            .ok_or("Enter a duration between 1 and 1440 minutes.")?;
        let start = match zone.from_local_datetime(&day.and_time(time)) {
            LocalResult::Single(at) => at,
            LocalResult::None => {
                return Err(
                    "The clocks change here. Choose an available local time.",
                );
            }
            // Editing the duration or minutes must not undo the choice
            // of which occurrence of a repeated time to record.
            LocalResult::Ambiguous(first, second) => {
                let current =
                    previous.and_then(|t| zone.timestamp_opt(t, 0).single());
                if current.is_some_and(|at| {
                    at.date_naive() == day
                        && at.offset().fix() == second.offset().fix()
                }) {
                    second
                } else {
                    first
                }
            }
        }
        .timestamp();
        Ok((start, start + minutes * 60))
    }

    pub fn problem(&self) -> Option<&'static str> {
        self.times(&Local, None).err()
    }
}

impl Draft {
    pub(super) fn change_time(&mut self, field: TimerField, value: String) {
        if self.rule.is_some() {
            return;
        }
        let Schedule::Timer { start, end, .. } = &mut self.schedule else {
            return;
        };
        let clock = self.clock.get_or_insert_with(|| Fields::at(*start, *end));
        let (target, limit) = match field {
            TimerField::Date => (&mut clock.date, 10),
            TimerField::Start => (&mut clock.time, 5),
            TimerField::Minutes => (&mut clock.minutes, 4),
        };
        if value.len() > limit {
            return;
        }
        *target = value;
        if let Ok((from, to)) = clock.times(&Local, Some(*start)) {
            *start = from;
            *end = to;
        }
    }

    pub(super) fn problem(&self) -> Option<&'static str> {
        if matches!(self.schedule, Schedule::Timer { .. })
            && self.title.trim().is_empty()
        {
            return Some("Enter a recording title.");
        }
        self.clock.as_ref().and_then(Fields::problem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn editing_minutes_preserves_the_selected_clock_offset() {
        // The local-time test suite runs with TZ=Europe/London. Other
        // hosts can run it in their own zone, including zones without DST.
        for (month, day) in [(10, 25), (11, 1)] {
            let LocalResult::Ambiguous(a, b) =
                Local.with_ymd_and_hms(2026, month, day, 1, 30, 0)
            else {
                continue;
            };
            let first = a.timestamp();
            let second = b.timestamp();
            assert_eq!(alternate(first), Some(second));
            assert_eq!(alternate(second), Some(first));
            assert_ne!(
                super::super::view::time(first),
                super::super::view::time(second)
            );
            for start in [first, second] {
                let mut fields = Fields::at(start, start + 1800);
                fields.minutes = "52".into();
                let (from, end) = fields.times(&Local, Some(start)).unwrap();
                assert_eq!((from, end), (start, start + 52 * 60));
            }
        }
    }

    #[test]
    fn durations_can_cross_midnight_and_refuse_partial_or_impossible_inputs() {
        let mut fields = Fields {
            date: "2028-02-29".into(),
            time: "23:50".into(),
            minutes: "40".into(),
        };
        let (start, end) = fields.times(&Utc, None).unwrap();
        assert_eq!(end - start, 2400);
        assert_eq!(
            DateTime::from_timestamp(end, 0).unwrap().to_rfc3339(),
            "2028-03-01T00:30:00+00:00"
        );
        fields.date = "2027-02-29".into();
        assert!(fields.times(&Utc, None).is_err());
        fields.date = "2027-02-28".into();
        fields.time = "25:00".into();
        assert!(fields.times(&Utc, None).is_err());
        fields.time = "21:00".into();
        for invalid in ["", "0", "1441", "-1", "1.5"] {
            fields.minutes = invalid.into();
            assert!(fields.times(&Utc, None).is_err());
        }
    }
}
