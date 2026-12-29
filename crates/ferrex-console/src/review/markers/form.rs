//! Millisecond editing shared by the browser and desktop console.
use super::{MarkerMap, MarkerPolicy, Segment, SegmentKind as Kind};
use ferrex_model::playback::cues::{CUE_GUARD_MS, MAX_CUES};

/// Labels in picker order, including protected content and extras.
pub const KINDS: [(Kind, &str); 7] = [
    (Kind::Opening, "Opening"),
    (Kind::Recap, "Recap"),
    (Kind::Ending, "Ending theme"),
    (Kind::Credits, "Credits"),
    (Kind::ExtraScene, "Extra scene"),
    (Kind::Preview, "Preview"),
    (Kind::Protected, "Keep playing"),
];

/// A known kind in the same words on both hosts.
pub fn name(kind: Kind) -> &'static str {
    KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or("Unknown", |(_, name)| *name)
}

/// Compact and lossless even on long films.
pub fn time(ms: u64) -> String {
    let (hours, minutes, seconds) =
        (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    let mut value = if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    };
    if !ms.is_multiple_of(1000) {
        value.push_str(format!(".{:03}", ms % 1000).trim_end_matches('0'));
    }
    value
}

pub(super) fn parse(text: &str) -> Option<u64> {
    let digits = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let (whole, fraction) = match text.trim().split_once('.') {
        Some((whole, fraction)) if (1..=3).contains(&fraction.len()) => (
            whole,
            digits(fraction)? * 10u64.pow((3 - fraction.len()) as u32),
        ),
        Some(_) => return None,
        None => (text.trim(), 0),
    };
    let mut parts = whole.rsplit(':');
    let seconds = digits(parts.next()?)?;
    let minutes = digits(parts.next()?)?;
    let hours = match parts.next() {
        Some(s) if minutes < 60 => digits(s)?,
        Some(_) => return None,
        None => 0,
    };
    if seconds >= 60 || parts.next().is_some() {
        return None;
    }
    hours
        .checked_mul(60)?
        .checked_add(minutes)?
        .checked_mul(60_000)?
        .checked_add(seconds * 1000 + fraction)
}

/// The form preserves partially entered timestamps without rounding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// What happens during this stretch.
    pub kind: Kind,
    /// Inclusive presentation start.
    pub start: String,
    /// Exclusive end.
    pub end: String,
}

impl From<Segment> for Row {
    fn from(s: Segment) -> Self {
        Self {
            kind: s.kind,
            start: time(s.start_ms),
            end: time(s.end_ms),
        }
    }
}

impl Row {
    fn segment(&self) -> Option<Segment> {
        Some(Segment {
            kind: self.kind,
            start_ms: parse(&self.start)?,
            end_ms: parse(&self.end)?,
        })
    }
}

/// An edit is an explicit replacement, including a deliberately empty list.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Draft {
    /// One editable row per interval.
    pub rows: Vec<Row>,
    /// Optional reviewed finish time, independent of jump offers.
    pub finish: String,
}

impl Draft {
    pub(super) fn from_map(map: &MarkerMap) -> Self {
        Self {
            rows: map.segments.iter().copied().map(Row::from).collect(),
            finish: map.finish_at_ms.map(time).unwrap_or_default(),
        }
    }

    pub(super) fn read(&self, duration: u64) -> Result<MarkerMap, String> {
        if self.rows.len() > MAX_CUES {
            return Err(format!("Use at most {MAX_CUES} segments per file."));
        }
        let mut segments = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            let n = index + 1;
            let Some(segment) = row.segment() else {
                return Err(format!(
                    "Check both times in row {n}. Use 1:25 or 1:02:03.450."
                ));
            };
            if segment.start_ms >= segment.end_ms || segment.end_ms > duration {
                return Err(format!(
                    "Row {n} needs a later end within this file."
                ));
            }
            segments.push(segment);
        }
        segments.sort_by_key(|s| s.start_ms);
        let mut prior = 0;
        let mut scene_end = 0;
        for s in &segments {
            if s.start_ms < prior {
                return Err(format!(
                    "Segments overlap at {}. Split or shorten one.",
                    time(s.start_ms)
                ));
            }
            if s.kind == Kind::ExtraScene {
                if s.start_ms.saturating_sub(scene_end) < CUE_GUARD_MS {
                    return Err(
                        "Leave at least 0.8 seconds before each extra scene."
                            .into(),
                    );
                }
                scene_end = s.end_ms;
            }
            prior = s.end_ms;
        }
        let finish_at_ms = if self.finish.trim().is_empty() {
            None
        } else {
            let mut edge = duration;
            for s in segments.iter().rev() {
                if s.end_ms != edge
                    || !matches!(
                        s.kind,
                        Kind::Credits | Kind::Ending | Kind::Preview
                    )
                {
                    break;
                }
                edge = s.start_ms;
            }
            let Some(finish) = parse(&self.finish).filter(|&t| {
                t > 0 && t <= duration && t >= edge.max(scene_end)
            }) else {
                return Err("Check the finish time. Account for the entire remaining runtime with credits, an ending theme or a preview.".into());
            };
            Some(finish)
        };
        Ok(MarkerMap {
            segments,
            finish_at_ms,
        })
    }

    pub(super) fn split(&mut self, index: usize) -> Result<(), String> {
        let Some(segment) = self
            .rows
            .get(index)
            .and_then(Row::segment)
            .filter(|s| s.end_ms.saturating_sub(s.start_ms) >= 2)
        else {
            return Err("Enter both times before splitting a segment.".into());
        };
        let mid = segment.start_ms + (segment.end_ms - segment.start_ms) / 2;
        let next = Segment {
            start_ms: mid,
            ..segment
        };
        self.rows[index].end = time(mid);
        self.rows.insert(index + 1, next.into());
        Ok(())
    }

    pub(super) fn add(&mut self, segment: Segment) {
        if self.rows.iter().any(|r| r.segment() == Some(segment)) {
            return;
        }
        // A scene inside a credit chapter splits the roll. The two remaining
        // intervals must be evaluated separately by the preview.
        if matches!(segment.kind, Kind::ExtraScene | Kind::Protected) {
            for (i, row) in self.rows.iter().enumerate() {
                let Some(roll) = row.segment() else { continue };
                if matches!(roll.kind, Kind::Ending | Kind::Credits)
                    && roll.start_ms <= segment.start_ms
                    && roll.end_ms >= segment.end_ms
                {
                    let parts = [
                        Segment {
                            end_ms: segment.start_ms,
                            ..roll
                        },
                        segment,
                        Segment {
                            start_ms: segment.end_ms,
                            ..roll
                        },
                    ];
                    self.rows.splice(
                        i..=i,
                        parts
                            .into_iter()
                            .filter(|s| s.start_ms < s.end_ms)
                            .map(Row::from),
                    );
                    return;
                }
            }
        }
        self.rows.push(segment.into());
    }
}

/// Independent switches for one library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    /// Offer playback navigation.
    Offers,
    /// Use a cut-specific ending.
    Completion,
    /// Schedule new arrivals.
    Analyze,
    /// Use verified transfers.
    Templates,
    /// Pause jobs without removing their results.
    Paused,
}

impl Flag {
    /// State in the current policy draft.
    pub fn get(self, policy: &MarkerPolicy) -> bool {
        match self {
            Self::Offers => policy.offers,
            Self::Completion => policy.completion,
            Self::Analyze => policy.analyze,
            Self::Templates => policy.use_templates,
            Self::Paused => policy.paused,
        }
    }

    pub(super) fn set(self, policy: &mut MarkerPolicy, on: bool) {
        match self {
            Self::Offers => policy.offers = on,
            Self::Completion => policy.completion = on,
            Self::Analyze => policy.analyze = on,
            Self::Templates => policy.use_templates = on,
            Self::Paused => policy.paused = on,
        }
    }
}

/// A clock or budget field on the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// Start hour in UTC.
    From,
    /// Stop hour in UTC.
    Until,
    /// Feature budget in MiB.
    Cache,
    /// First frame of a row.
    Start(usize),
    /// End of a row.
    End(usize),
    /// Explicitly confirmed final story beat.
    Finish,
    /// Read-only start of a reported skip.
    ReportStart(usize),
    /// Read-only landing of a reported skip.
    ReportTarget(usize),
}

/// Scheduled work and bounds, including partially typed values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// Boolean settings.
    pub policy: MarkerPolicy,
    /// UTC hour, inclusive.
    pub from: String,
    /// UTC hour, exclusive.
    pub until: String,
    /// Disposable feature budget.
    pub cache: String,
}

impl From<MarkerPolicy> for Settings {
    fn from(policy: MarkerPolicy) -> Self {
        Self {
            from: policy.from_hour.to_string(),
            until: policy.until_hour.to_string(),
            cache: policy.cache_mib.to_string(),
            policy,
        }
    }
}

impl Settings {
    pub(super) fn read(&self) -> Result<MarkerPolicy, String> {
        let hour = |text: &str| {
            text.trim()
                .parse::<u8>()
                .ok()
                .filter(|&h| h < 24)
                .ok_or_else(|| "Enter UTC hours between 0 and 23.".to_owned())
        };
        let cache_mib = self
            .cache
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&n| n <= 16_384)
            .ok_or_else(|| {
                "Set the cache between 0 and 16,384 MiB.".to_owned()
            })?;
        Ok(MarkerPolicy {
            from_hour: hour(&self.from)?,
            until_hour: hour(&self.until)?,
            cache_mib,
            ..self.policy.clone()
        })
    }
}
