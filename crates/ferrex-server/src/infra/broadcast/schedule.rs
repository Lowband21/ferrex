//! Durable intent, guide expansion and capacity forecasts are independent of
//! active viewers. Clock and guide inputs are explicit for restart tests.
use super::{
    Channel, Directory, Settings, Source,
    guide::{airing_id, normalized},
    wire::{
        AiringChoice, Genre, Options, Preference, Programme, Recording, Rule,
        Schedule, Status,
    },
};
use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use uuid::Uuid;

pub(super) type Lineups = HashMap<Uuid, Arc<Directory>>;
pub(super) type Answer<T> = std::result::Result<T, &'static str>;
const DAY: i64 = 86400;
const HORIZON: i64 = 14 * DAY;
const MAX_RULES: usize = 256;
const MAX_FUTURE: usize = 4096;
const CAPACITY: &str = "No tuner is free for this airing. Try a different priority or another showing.";
const TRIM: &str =
    "Removing the padding on this rule would avoid the tuner conflict.";
const TRIM_BOTH: &str = "These programmes fit without your recording padding. Check the start and end padding on the overlapping rules.";
const PAUSED: &str =
    "Live TV is off for this source. Existing recordings are still available.";
const MISSING: &str =
    "The channel is unavailable. Check the source or schedule another showing.";

/// This cycle's known ceilings and access changes. Unknown grants have
/// no effect on forecasts. Admission still requires a fresh positive check.
#[derive(Default)]
pub(super) struct Availability {
    pub streams: HashMap<Uuid, u16>,
    pub denied: HashSet<(Uuid, Uuid)>,
    pub incomplete: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Ledger {
    pub rules: BTreeMap<Uuid, Saved>,
    pub jobs: BTreeMap<Uuid, Job>,
    pub preferences: BTreeMap<Uuid, BTreeMap<Uuid, Preference>>,
    /// Compact suppression records survive deletion of the media.
    pub history: BTreeMap<Uuid, BTreeMap<Uuid, i64>>,
    /// Remember an explicitly skipped airing if its trash expires before airtime.
    pub skipped: BTreeMap<Uuid, i64>,
    /// A late retry must not revive a cancelled series with no episodes
    /// or create a second instant recording after its first window closed.
    retired: BTreeMap<Uuid, i64>,
    pub pending_purge: std::collections::BTreeSet<Uuid>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Saved {
    pub owner: Uuid,
    pub source: Uuid,
    pub rule: Rule,
    pub station: String,
    pub chosen: Programme,
    pub episode_key: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Job {
    pub owner: Uuid,
    pub source: Uuid,
    pub detail: Recording,
    pub options: Options,
    pub identity: Uuid,
    pub interrupted: bool,
    /// A named news or sports series still has its own broadcast genre.
    #[serde(default)]
    pub series_rule: bool,
    #[serde(default)]
    pub guide_conflict: bool,
    pub prior_status: Option<Status>,
    pub recover_media: Option<super::wire::Published>,
    /// Last observed playback time until this recording has a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played_ms: Option<u64>,
}

impl Job {
    pub fn scheduled(&self) -> bool {
        matches!(self.detail.status, Status::Upcoming | Status::Conflict)
    }
    pub fn finished(&self) -> bool {
        matches!(self.detail.status, Status::Completed | Status::Partial)
    }
    pub fn series(&self) -> bool {
        self.series_rule
            || self.detail.programme.genre == Genre::Series
            || self.detail.programme.episode.is_some()
    }
    pub fn fail(&mut self, problem: impl Into<String>) {
        self.detail.status = Status::Failed;
        self.detail.problem = Some(problem.into());
    }
    pub fn trash(&mut self, until: i64) -> Answer<()> {
        if self.detail.permanent {
            return Err("Permanent media is managed by its library");
        }
        if !self.finished()
            && !matches!(self.detail.status, Status::Failed | Status::Cancelled)
        {
            return Err("Stop the capture before deleting it");
        }
        self.prior_status = Some(self.detail.status);
        self.recover_media = self.detail.media.take();
        self.detail.status = Status::Deleted;
        self.detail.recover_until = Some(until);
        Ok(())
    }
    pub fn restore(&mut self, now: i64) -> Answer<()> {
        if self.detail.status != Status::Deleted
            || self.detail.recover_until.is_none_or(|t| t <= now)
        {
            return Err("This recording is no longer recoverable");
        }
        self.detail.status =
            self.prior_status.take().ok_or("Missing original state")?;
        self.detail.media = self.recover_media.take();
        self.detail.recover_until = None;
        self.detail.protected = true;
        Ok(())
    }
}

fn timer(id: Uuid, title: &str, start: i64, end: i64) -> Programme {
    Programme {
        id: airing_id(id, start),
        end_inferred: false,
        title: title.to_owned(),
        start,
        end,
        subtitle: None,
        description: None,
        genre: Genre::Other,
        season: None,
        episode: None,
        new: None,
        categories: vec![],
        date: None,
    }
}

pub(super) fn validate(options: &Options) -> Answer<()> {
    if options.before > 6 * 3600
        || options.after > 6 * 3600
        || options.keep_days == Some(0)
        || options.keep_latest == Some(0)
        || !(-100..=100).contains(&options.priority)
    {
        return Err(
            "Use up to six hours of padding, positive retention and a priority from −100 to 100",
        );
    }
    Ok(())
}

fn weekly(
    first: i64,
    weekdays: &[u8],
    zone: Option<&str>,
    now: i64,
) -> Answer<Vec<i64>> {
    const INVALID: &str = "Select weekdays and a valid local time zone";
    if weekdays.len() > 7 || weekdays.iter().any(|day| !(1..=7).contains(day)) {
        return Err(INVALID);
    }
    let tz = TimeZone::get(zone.unwrap_or("UTC")).map_err(|_| INVALID)?;
    let local = |s| {
        Timestamp::from_second(s)
            .map(|t| t.to_zoned(tz.clone()))
            .map_err(|_| INVALID)
    };
    let selected = local(first)?;
    let time = selected.time();
    let mut date = local((now - 2 * DAY).max(first))?.date();
    let mut starts = Vec::new();
    for _ in 0..18 {
        if weekdays.contains(&(date.weekday().to_monday_one_offset() as u8)) {
            // The selected first occurrence has an exact instant. Resolving
            // the same wall time again at fall-back can choose the earlier
            // hour, then drop today's recording as preceding the rule.
            let at = if date == selected.date() {
                first
            } else {
                date.to_datetime(time)
                    .to_zoned(tz.clone())
                    .map_err(|_| INVALID)?
                    .timestamp()
                    .as_second()
            };
            if at >= first && at <= now + HORIZON {
                starts.push(at);
            }
        }
        date = date.tomorrow().map_err(|_| INVALID)?;
    }
    Ok(starts)
}

fn identity(source: Uuid, p: &Programme, provider_key: Option<&str>) -> Uuid {
    let title = normalized(&p.title);
    let key = if let Some(key) = provider_key {
        format!("provider:{key}")
    } else if let (Some(s), Some(e)) = (p.season, p.episode) {
        format!("{title}:s{s}e{e}")
    } else if matches!(p.genre, Genre::News | Genre::Sport) {
        // "Evening edition" and "Live" are frequently identical on every
        // occurrence. Keep the airing when the guide has no episode key.
        return p.id;
    } else if let Some(subtitle) = &p.subtitle
        && normalized(subtitle) != title
    {
        format!("{title}:{}", normalized(subtitle))
    } else if p.genre == Genre::Film && p.date.is_some() {
        format!("{title}:{:?}", p.date)
    } else {
        // News and similar daily programmes can have identical titles. A
        // missing episode number is not evidence that two shows are repeats.
        return p.id;
    };
    Uuid::new_v5(&source, key.as_bytes())
}

impl Saved {
    pub fn key(owner: Uuid, request: Uuid) -> Uuid {
        Uuid::new_v5(&owner, request.as_bytes())
    }

    pub fn new(
        owner: Uuid,
        request: Uuid,
        channel: &Channel,
        schedule: Schedule,
        options: Options,
        now: i64,
    ) -> Answer<Self> {
        validate(&options)?;
        let station = &channel.station;
        let chosen = match &schedule {
            Schedule::Programme { programme }
            | Schedule::Series { programme, .. } => station
                .programmes
                .iter()
                .find(|p| p.id == *programme)
                .filter(|p| {
                    p.end > now || matches!(schedule, Schedule::Series { .. })
                })
                .cloned()
                .ok_or("That airing has ended or the guide has changed")?,
            Schedule::Now { seconds } => {
                if seconds.is_some_and(|n| !(1..=86400).contains(&n)) {
                    return Err("Choose a duration up to 24 hours");
                }
                let mut p = station.at(now).cloned().unwrap_or_else(|| {
                    timer(station.id, &station.name, now, now + 3600)
                });
                p.start = now;
                if let Some(seconds) = seconds {
                    p.end = now + i64::from(*seconds);
                    p.end_inferred = false;
                }
                p
            }
            Schedule::Timer {
                title,
                start,
                end,
                weekdays,
                zone,
            } => {
                if title.trim().is_empty()
                    || title.chars().count() > 256
                    || title.chars().any(char::is_control)
                    || *start < 0
                    || *start > now + 366 * DAY
                    || *end <= *start
                    || *end - *start > DAY
                    || (weekdays.is_empty() && *end <= now)
                {
                    return Err(
                        "Choose a title and a valid time range up to 24 hours",
                    );
                }
                if !weekdays.is_empty() {
                    weekly(*start, weekdays, zone.as_deref(), now)?;
                }
                timer(station.id, title.trim(), *start, *end)
            }
        };
        if matches!(schedule, Schedule::Series { .. })
            && chosen.genre == Genre::Film
        {
            return Err("Choose Record programme for a film");
        }
        let id = Self::key(owner, request);
        let episode_key = channel.episode_key(chosen.id).map(str::to_owned);
        Ok(Self {
            owner,
            source: station.source,
            station: station.name.clone(),
            rule: Rule {
                id,
                source: station.source,
                channel: station.id,
                title: chosen.title.clone(),
                schedule,
                options,
                problem: None,
            },
            chosen,
            episode_key,
        })
    }

    pub fn series(&self) -> bool {
        self.recurring()
            || self.chosen.genre == Genre::Series
            || self.chosen.episode.is_some()
    }

    pub fn recurring(&self) -> bool {
        matches!(&self.rule.schedule, Schedule::Series { .. })
            || matches!(&self.rule.schedule,Schedule::Timer{weekdays,..} if !weekdays.is_empty())
    }

    fn candidates(
        &mut self,
        channel: Option<&Channel>,
        now: i64,
    ) -> Vec<(Programme, Option<String>)> {
        let rule = &mut self.rule;
        rule.problem = None;
        match &rule.schedule {
            Schedule::Series { new_only, .. } => {
                let Some(channel) = channel else {
                    rule.problem = Some(MISSING.into());
                    return vec![];
                };
                let name = normalized(&rule.title);
                let mut result = Vec::new();
                let mut unknown = false;
                for p in channel.programmes(now, now + HORIZON) {
                    if p.genre == Genre::Film || normalized(&p.title) != name {
                        continue;
                    }
                    if *new_only && p.new != Some(true) {
                        unknown |= p.new.is_none();
                        continue;
                    }
                    let mut p = p.clone();
                    if p.genre == Genre::Other {
                        p.genre = Genre::Series;
                    }
                    result.push((
                        p.clone(),
                        channel.episode_key(p.id).map(str::to_owned),
                    ));
                }
                if unknown {
                    rule.problem = Some(
                        "Skipped airings without a new-episode marker. Record all to include them.".into(),
                    );
                } else if result.is_empty() {
                    rule.problem = Some(
                        "No matching airings yet. This rule follows future guide updates.".into(),
                    );
                }
                result
            }
            Schedule::Timer {
                start,
                end,
                weekdays,
                zone,
                title,
            } if !weekdays.is_empty() => {
                match weekly(*start, weekdays, zone.as_deref(), now) {
                    Ok(starts) => starts
                        .into_iter()
                        .filter(|s| *s + (*end - *start) > now)
                        .map(|s| {
                            let mut occurrence = timer(
                                rule.channel,
                                title,
                                s,
                                s + (*end - *start),
                            );
                            occurrence.genre = Genre::Series;
                            (occurrence, None)
                        })
                        .collect(),
                    Err(problem) => {
                        rule.problem = Some(problem.into());
                        vec![]
                    }
                }
            }
            _ => vec![(self.chosen.clone(), self.episode_key.clone())],
        }
    }
}

impl Ledger {
    /// Positions are one-based within the viewer's pinned stations. A move
    /// inserts before the previous occupant, even when the lineup is paged,
    /// filtered, or two successive edits arrive in the same second.
    pub fn prefer(
        &mut self,
        user: Uuid,
        channel: Uuid,
        preference: Preference,
    ) {
        let prefs = self.preferences.entry(user).or_default();
        let old = prefs.remove(&channel).unwrap_or_default();
        if preference != Preference::default() {
            prefs.insert(channel, preference);
        }
        if old.order != preference.order {
            let mut pins: Vec<_> = prefs
                .iter()
                .filter(|(id, _)| **id != channel)
                .filter_map(|(id, state)| state.order.map(|n| (n, *id)))
                .collect();
            pins.sort_unstable();
            if let Some(rank) = preference.order {
                let index = rank.saturating_sub(1).max(0) as usize;
                pins.insert(index.min(pins.len()), (rank, channel));
            }
            for (i, (_, id)) in pins.into_iter().enumerate() {
                if let Some(state) = prefs.get_mut(&id) {
                    state.order = Some((i + 1) as i32);
                }
            }
        }
        if prefs.is_empty() {
            self.preferences.remove(&user);
        }
    }

    pub fn previous(
        &self,
        id: Uuid,
        channel: Uuid,
        schedule: &Schedule,
        options: Options,
    ) -> Answer<Option<&Saved>> {
        if let Some(existing) = self.rules.get(&id) {
            if &existing.rule.schedule != schedule
                || existing.rule.channel != channel
                || existing.rule.options != options
            {
                return Err(
                    "This request belongs to a different schedule. Refresh and check Recordings.",
                );
            }
            return Ok(Some(existing));
        }
        if self.retired.contains_key(&id)
            || self.jobs.values().any(|job| job.detail.rule == id)
        {
            return Err(
                "This schedule ended or was cancelled. Start a new recording from the guide.",
            );
        }
        Ok(None)
    }

    pub fn add(&mut self, rule: Saved) -> Answer<()> {
        let key = &rule.rule;
        if self
            .previous(key.id, key.channel, &key.schedule, key.options)?
            .is_some()
        {
            return Ok(());
        }
        if self
            .rules
            .values()
            .filter(|r| r.owner == rule.owner)
            .count()
            >= MAX_RULES
        {
            return Err("Remove an unused rule before scheduling another");
        }
        self.rules.insert(rule.rule.id, rule);
        Ok(())
    }

    /// A guide can move an episode after it was booked. Keep the recording
    /// id and any viewer edits. Only follow a nearby, unambiguous match.
    /// An absent guide is not evidence that a programme was cancelled.
    pub fn reconcile(&mut self, directory: &Directory, now: i64) {
        if directory.guide_problem.is_some() {
            return;
        }
        let channels = directory
            .channels
            .iter()
            .map(|c| (c.station.id, c))
            .collect::<HashMap<_, _>>();
        for job in self.jobs.values_mut().filter(|j| {
            j.source == directory.source
                && j.scheduled()
                && j.detail.start > now
                && j.detail.bytes == 0
        }) {
            let Some(saved) = self.rules.get_mut(&job.detail.rule) else {
                continue;
            };
            let series = match saved.rule.schedule {
                Schedule::Series { new_only, .. } => Some(new_only),
                Schedule::Programme { .. } => None,
                _ => continue,
            };
            let Some(channel) = channels.get(&job.detail.channel) else {
                continue;
            };
            let booked = &job.detail.programme;
            let programmes = &channel.station.programmes;
            let first = programmes
                .partition_point(|p| p.start < booked.start - 6 * 3600);
            let last = programmes
                .partition_point(|p| p.start <= booked.start + 6 * 3600);
            let nearby = &programmes[first..last];
            let slot = nearby
                .iter()
                .find(|p| p.start <= booked.start && p.end > booked.start);
            let matches = |p: &Programme| {
                if (series.is_some() && p.genre == Genre::Film)
                    || (series == Some(true) && p.new != Some(true))
                {
                    return false;
                }
                if normalized(&p.title) != normalized(&booked.title) {
                    return false;
                }
                if job.identity == booked.id {
                    return p.start.abs_diff(booked.start) < 1800;
                }
                identity(job.source, p, channel.episode_key(p.id))
                    == job.identity
            };
            // Later repeats can have the same episode key. Only a showing
            // that overlaps the booked airing is a correction to its times.
            let mut alternatives = nearby.iter().filter(|p| {
                p.end > now
                    && p.end > booked.start
                    && p.start < booked.end
                    && matches(p)
            });
            let same = nearby
                .iter()
                .find(|p| p.start == booked.start && matches(p));
            let updated = same.or_else(|| {
                let candidate = alternatives.next()?;
                alternatives.next().is_none().then_some(candidate)
            });
            let Some(updated) = updated else {
                if slot.is_some() {
                    job.guide_conflict = true;
                }
                continue;
            };
            let mut programme = updated.clone();
            if series.is_some() && programme.genre == Genre::Other {
                programme.genre = Genre::Series;
            }
            let key = channel.episode_key(programme.id);
            if series.is_none() {
                saved.chosen = programme.clone();
                saved.episode_key = key.map(str::to_string);
            }
            job.guide_conflict = false;
            job.identity = identity(job.source, &programme, key);
            job.detail.start = programme.start - i64::from(job.options.before);
            job.detail.end = programme.end + i64::from(job.options.after);
            job.detail.programme = programme;
        }
    }

    pub fn expand(
        &mut self,
        lineups: &Lineups,
        now: i64,
        running: impl Fn(Uuid) -> bool,
    ) {
        self.skipped.retain(|_, end| *end > now);
        self.retired.retain(|_, until| *until > now);
        self.rules.retain(|id, r| {
            let keep = r.recurring()
                || r.chosen.end + i64::from(r.rule.options.after) > now;
            if !keep {
                self.retired.insert(*id, now + DAY);
            }
            keep
        });
        let mut occurrences = HashSet::new();
        let mut known = HashSet::new();
        let mut counts = HashMap::<Uuid, usize>::new();
        for job in self.jobs.values() {
            occurrences.insert((job.detail.rule, job.detail.programme.id));
            if !job.guide_conflict
                && !matches!(
                    job.detail.status,
                    Status::Failed | Status::Cancelled
                )
            {
                known.insert((job.owner, job.identity));
            }
            if job.scheduled() {
                *counts.entry(job.owner).or_default() += 1;
            }
        }
        for saved in self.rules.values_mut() {
            if !running(saved.source) {
                saved.rule.problem = Some(PAUSED.into());
                continue;
            }
            let channel = lineups.get(&saved.source).and_then(|d| {
                d.channels
                    .iter()
                    .find(|c| c.station.id == saved.rule.channel)
            });
            let candidates = saved.candidates(channel, now);
            let rule = &mut saved.rule;
            for (p, provider_key) in candidates {
                let id = Uuid::new_v5(&rule.id, p.id.as_bytes());
                if self.jobs.contains_key(&id)
                    || occurrences.contains(&(rule.id, p.id))
                    || self.skipped.contains_key(&id)
                {
                    continue;
                }
                let identity =
                    identity(saved.source, &p, provider_key.as_deref());
                if !rule.options.allow_repeats
                    && (known.contains(&(saved.owner, identity))
                        || self
                            .history
                            .get(&saved.owner)
                            .is_some_and(|h| h.contains_key(&identity)))
                {
                    if !matches!(rule.schedule, Schedule::Series { .. }) {
                        rule.problem = Some(
                            "Already recorded or scheduled. Allow repeats to make another copy.".into(),
                        );
                    }
                    continue;
                }
                let count = counts.entry(saved.owner).or_default();
                if *count >= MAX_FUTURE {
                    rule.problem = Some(
                        "Schedule limit reached. Remove an unused rule.".into(),
                    );
                    break;
                }
                if p.end <= now {
                    continue;
                }
                *count += 1;
                known.insert((saved.owner, identity));
                let options = rule.options;
                let detail = Recording {
                    overlaps: Vec::new(),
                    id,
                    source: saved.source,
                    rule: rule.id,
                    channel: rule.channel,
                    station: saved.station.clone(),
                    start: p.start - i64::from(options.before),
                    end: p.end + i64::from(options.after),
                    programme: p,
                    status: Status::Upcoming,
                    problem: None,
                    shared: false,
                    protected: false,
                    permanent: false,
                    recover_until: None,
                    bytes: 0,
                    duration_ms: 0,
                    media: None,
                };
                self.jobs.insert(
                    id,
                    Job {
                        owner: saved.owner,
                        source: saved.source,
                        detail,
                        identity,
                        options,
                        interrupted: false,
                        guide_conflict: false,
                        series_rule: matches!(
                            rule.schedule,
                            Schedule::Series { .. }
                        ),
                        prior_status: None,
                        recover_media: None,
                        played_ms: None,
                    },
                );
            }
        }
    }

    /// The same eligibility check drives the offer and the write. Never
    /// skip a protected airing, a live capture, or a job awaiting recovery.
    pub fn choice(
        &self,
        owner: Uuid,
        record: Uuid,
        skip: Uuid,
        now: i64,
    ) -> Option<AiringChoice> {
        let a = self.jobs.get(&record)?;
        let b = self.jobs.get(&skip)?;
        if a.source != b.source
            || a.detail.status != Status::Conflict
            || b.detail.status != Status::Upcoming
            || !a.detail.overlaps.contains(&skip)
            || b.detail.protected
            || [a, b].iter().any(|j| {
                j.owner != owner
                    || j.interrupted
                    || j.detail.start <= now
                    || j.detail.bytes > 0
                    || j.detail.media.is_some()
            })
        {
            return None;
        }
        Some(AiringChoice {
            record: (&a.detail).into(),
            skip: (&b.detail).into(),
        })
    }

    /// Try the change on a disposable plan. One tuner can carry multiple
    /// recordings, and a second conflict may occur later in the same slot.
    pub fn record_instead(
        &mut self,
        owner: Uuid,
        choice: AiringChoice,
        now: i64,
        replan: impl FnOnce(&mut Self),
    ) -> Answer<()> {
        let record = choice.record.id;
        let skip = choice.skip.id;
        if self.choice(owner, record, skip, now) != Some(choice) {
            return Err(
                "The bookings changed. Nothing was skipped. Refresh and check both airings.",
            );
        }
        let mut trial = self.clone();
        let other =
            &mut trial.jobs.get_mut(&skip).expect("checked booking").detail;
        other.status = Status::Cancelled;
        other.problem = None;
        other.overlaps.clear();
        replan(&mut trial);
        let scheduled = |id: &Uuid| {
            trial
                .jobs
                .get(id)
                .is_some_and(|j| j.detail.status == Status::Upcoming)
        };
        if !scheduled(&record)
            || self.jobs.iter().any(|(id, j)| {
                *id != skip
                    && j.detail.status == Status::Upcoming
                    && !scheduled(id)
            })
        {
            return Err(
                "The new schedule still has a conflict. Nothing was skipped. Try shorter padding or a later showing.",
            );
        }
        *self = trial;
        Ok(())
    }

    pub fn revise(
        &mut self,
        owner: Uuid,
        rule: Uuid,
        options: Options,
        new_only: Option<bool>,
    ) -> Answer<()> {
        validate(&options)?;
        let saved = self
            .rules
            .get_mut(&rule)
            .filter(|r| r.owner == owner)
            .ok_or("Rule unavailable")?;
        let old = saved.rule.options;
        let tighten = if let Some(filter) = new_only {
            let Schedule::Series { new_only, .. } = &mut saved.rule.schedule
            else {
                return Err("Only a series can filter new episodes");
            };
            let changed = !*new_only && filter;
            *new_only = filter;
            changed
        } else {
            false
        };
        saved.rule.options = options;
        let deduplicate = old.allow_repeats && !options.allow_repeats;
        if tighten || deduplicate {
            // Reconsider only plans. Keep explicit skips, protected entries, and
            // every capture, including a job awaiting restart with no checkpoint.
            let mut seen: HashSet<Uuid> = self
                .history
                .get(&owner)
                .into_iter()
                .flat_map(|h| h.keys().copied())
                .collect();
            let mut pending = Vec::new();
            for job in self.jobs.values().filter(|j| j.owner == owner) {
                if job.detail.rule == rule
                    && job.scheduled()
                    && !job.detail.protected
                    && job.detail.bytes == 0
                    && !job.interrupted
                {
                    pending.push((job.detail.start, job.detail.id));
                } else if !job.guide_conflict
                    && !matches!(
                        job.detail.status,
                        Status::Failed | Status::Cancelled
                    )
                {
                    seen.insert(job.identity);
                }
            }
            pending.sort_unstable();
            for (_, id) in pending {
                let job = &self.jobs[&id];
                if (tighten && job.detail.programme.new != Some(true))
                    || (deduplicate
                        && !job.guide_conflict
                        && !seen.insert(job.identity))
                {
                    self.jobs.remove(&id);
                }
            }
        }
        for job in self.jobs.values_mut().filter(|j| j.detail.rule == rule) {
            if !job.scheduled() {
                if !job.detail.permanent {
                    job.options.keep_days = options.keep_days;
                    job.options.keep_latest = options.keep_latest;
                }
                continue;
            }
            job.detail.start =
                job.detail.programme.start - i64::from(options.before);
            job.detail.end =
                job.detail.programme.end + i64::from(options.after);
            job.options = options;
        }
        Ok(())
    }

    pub fn cancel_rule(
        &mut self,
        owner: Uuid,
        rule: Uuid,
        now: i64,
    ) -> Answer<()> {
        if self.rules.get(&rule).is_none_or(|r| r.owner != owner) {
            return Err("Rule unavailable");
        }
        self.rules.remove(&rule);
        self.retired.insert(rule, now + DAY);
        for job in self
            .jobs
            .values_mut()
            .filter(|j| j.detail.rule == rule && j.scheduled())
        {
            job.detail.status = Status::Cancelled;
            job.detail.problem = None;
        }
        Ok(())
    }

    pub fn has_imminent_conflict(&self, now: i64) -> bool {
        self.jobs.values().any(|j| {
            j.detail.status == Status::Conflict
                && j.detail.start <= now.saturating_add(90)
                && j.detail.end > now
        })
    }

    /// Assign active recordings first. At each boundary count distinct
    /// upstreams, not overlapping programmes. Back-to-back times never clash.
    pub fn forecast(
        &mut self,
        settings: &Settings,
        lineups: &Lineups,
        limits: &Availability,
        space: bool,
        now: i64,
    ) {
        let mut order = self
            .jobs
            .values()
            .filter(|j| j.scheduled() || j.detail.status == Status::Recording)
            .map(|j| {
                (
                    j.detail.status != Status::Recording,
                    Reverse(j.options.priority),
                    j.detail.start,
                    j.detail.id,
                )
            })
            .collect::<Vec<_>>();
        order.sort_unstable();
        let mut reserved = HashMap::<Uuid, Reservations>::new();
        for (_, _, _, id) in order {
            let job = self.jobs.get_mut(&id).expect("existing job");
            let source = settings
                .sources
                .iter()
                .find(|s| s.id == job.source && s.can_record(job.owner));
            let directory = lineups.get(&job.source);
            let streams = limits
                .streams
                .get(&job.source)
                .copied()
                .unwrap_or_else(|| directory.map_or(0, |d| d.streams));
            let slots = reserved.entry(job.source).or_default();
            let slot = Slot::of(job, source);
            job.detail.overlaps.clear();
            if job.detail.status == Status::Recording {
                slots.add(slot, job);
                continue;
            }
            if job.detail.end <= now {
                if job.detail.bytes > 0 {
                    job.interrupted = true;
                    job.detail.status = Status::Finalizing;
                    continue;
                }
                let problem = job.detail.problem.take().unwrap_or_else(|| {
                    "The server missed the recording window".into()
                });
                job.fail(problem);
                continue;
            }
            let reason = if job.guide_conflict {
                Some(
                    "The guide changed and this airing no longer matches. Cancel it or choose a new showing.",
                )
            } else if source.is_some_and(|s| s.recordings_only) {
                Some(PAUSED)
            } else if limits.denied.contains(&(job.source, job.owner)) {
                Some(
                    "Recording access changed. Check source and library permissions.",
                )
            } else if source.is_none()
                || !directory.is_some_and(|d| {
                    d.channels
                        .iter()
                        .any(|c| c.station.id == job.detail.channel)
                })
            {
                Some(MISSING)
            } else if streams == 0 {
                Some(
                    "The provider account is disabled or no longer allows live TV.",
                )
            } else if !space {
                Some(
                    "Not enough storage. Free space or change the recording quota.",
                )
            } else {
                slots.conflict(slot, job, streams, now)
            };
            if let Some(reason) = reason {
                job.detail.status = Status::Conflict;
                job.detail.problem = Some(reason.into());
            } else {
                slots.add(slot, job);
                job.detail.status = Status::Upcoming;
                job.detail.problem = None;
            }
        }
    }
}

#[derive(Debug, Copy, Clone)]
struct Slot {
    start: i64,
    end: i64,
    key: Uuid,
}

impl Slot {
    fn of(j: &Job, source: Option<&Source>) -> Self {
        Self {
            start: j.detail.start,
            end: j.detail.end,
            key: if source.is_some_and(|s| s.share) {
                j.detail.channel
            } else {
                j.detail.id
            },
        }
    }
}

impl Slot {
    fn without_padding(self, job: &Job) -> Self {
        Self {
            start: job.detail.programme.start,
            end: job.detail.programme.end,
            ..self
        }
    }

    fn occupies(self, at: i64) -> bool {
        self.start <= at && at < self.end
    }
}

#[derive(Default)]
struct Reservations {
    slots: Vec<Slot>,
    // Keep account information on the server. Never return the number,
    // time or identities of another viewer's bookings.
    owners: Vec<(Uuid, Uuid, Slot)>,
}

impl Reservations {
    fn add(&mut self, slot: Slot, job: &Job) {
        self.slots.push(slot);
        let shorter = if job.detail.status == Status::Recording {
            slot
        } else {
            slot.without_padding(job)
        };
        self.owners.push((job.owner, job.detail.id, shorter));
    }

    fn conflict(
        &self,
        slot: Slot,
        job: &mut Job,
        limit: u16,
        now: i64,
    ) -> Option<&'static str> {
        let at = blocked_at(&self.slots, slot, limit)?;
        if limit == 0 {
            return Some(CAPACITY);
        }
        job.detail.overlaps.extend(
            self.slots
                .iter()
                .zip(&self.owners)
                .filter_map(|(s, (owner, id, _))| {
                    (*owner == job.owner && s.key != slot.key && s.occupies(at))
                        .then_some(*id)
                })
                .take(6),
        );
        let shorter = slot.without_padding(job);
        if shorter.end > now {
            if fits(&self.slots, shorter, limit) {
                return Some(TRIM);
            }
            if !job.detail.overlaps.is_empty() {
                let trimmed = self
                    .slots
                    .iter()
                    .zip(&self.owners)
                    .map(
                        |(s, (owner, _, short))| {
                            if *owner == job.owner { *short } else { *s }
                        },
                    )
                    .collect::<Vec<_>>();
                if fits(&trimmed, shorter, limit) {
                    return Some(TRIM_BOTH);
                }
            }
        }
        Some(CAPACITY)
    }
}

fn fits(accepted: &[Slot], candidate: Slot, limit: u16) -> bool {
    blocked_at(accepted, candidate, limit).is_none()
}

fn blocked_at(accepted: &[Slot], candidate: Slot, limit: u16) -> Option<i64> {
    if limit == 0 {
        return Some(candidate.start);
    }
    let mut events = Vec::new();
    for s in accepted {
        if s.start >= candidate.end
            || s.end <= candidate.start
            || s.key == candidate.key
        {
            continue;
        }
        events.push((s.start.max(candidate.start), true, s.key));
        events.push((s.end.min(candidate.end), false, s.key));
    }
    events.sort_unstable();
    let mut open = HashMap::<Uuid, usize>::new();
    for (at, start, key) in events {
        if start {
            *open.entry(key).or_default() += 1;
            if open.len() >= usize::from(limit) {
                return Some(at);
            }
        } else if let Some(n) = open.get_mut(&key) {
            *n -= 1;
            if *n == 0 {
                open.remove(&key);
            }
        }
    }
    None
}

impl Ledger {
    /// Trash has no deadline while its source is unconfigured. Reopening a
    /// library grants a full recovery period, even after a lengthy outage.
    pub fn recovery_windows(
        &mut self,
        settings: Option<&Settings>,
        now: i64,
    ) -> bool {
        let mut changed = false;
        for job in self
            .jobs
            .values_mut()
            .filter(|j| j.detail.status == Status::Deleted)
        {
            let available = settings
                .filter(|s| s.sources.iter().any(|item| item.id == job.source));
            match (available, job.detail.recover_until) {
                (Some(s), None) => {
                    job.detail.recover_until =
                        Some(now + i64::from(s.storage.trash_hours) * 3600);
                    changed = true;
                }
                (None, Some(_)) => {
                    job.detail.recover_until = None;
                    changed = true;
                }
                _ => {}
            }
        }
        changed
    }

    /// Mark victims first. A separate committed transition hides the media
    /// from the catalogue. Space is reclaimed only after the recovery window.
    pub fn expired(
        &self,
        policy: &super::StoragePolicy,
        used: u64,
        pressure: bool,
        now: i64,
        managed: impl Fn(Uuid) -> bool,
    ) -> Vec<Uuid> {
        let mut candidates = self
            .jobs
            .values()
            .filter(|j| {
                j.finished()
                    && !j.detail.protected
                    && !j.detail.permanent
                    && managed(j.source)
            })
            .collect::<Vec<_>>();
        candidates.sort_by_key(|j| Reverse((j.detail.end, j.detail.id)));
        let mut by_rule = HashMap::<Uuid, u16>::new();
        let mut remove = Vec::new();
        let mut survivors = Vec::new();
        let mut future = used.saturating_sub(
            self.jobs
                .values()
                .filter(|j| {
                    j.detail.status == Status::Deleted
                        && j.detail.recover_until.is_some()
                })
                .map(|j| j.detail.bytes)
                .sum(),
        );
        for job in candidates {
            let age = job
                .options
                .keep_days
                .into_iter()
                .chain(policy.keep_days)
                .min();
            let latest = job
                .options
                .keep_latest
                .into_iter()
                .chain(policy.keep_latest)
                .min();
            let position = by_rule.entry(job.detail.rule).or_default();
            *position = position.saturating_add(1);
            if latest.is_some_and(|n| *position > n)
                || age
                    .is_some_and(|d| job.detail.end + i64::from(d) * DAY <= now)
            {
                remove.push(job.detail.id);
                future = future.saturating_sub(job.detail.bytes);
            } else {
                survivors.push(job);
            }
        }
        if policy.near_quota(used) || pressure {
            // Do not put every recording in the trash just because another
            // application's data grew. Stop after enough *pending* space.
            let target = if pressure {
                used.saturating_sub(policy.reserve().max(128 << 20))
            } else {
                policy.quota() - policy.quota() / 10
            };
            for job in survivors.into_iter().rev() {
                if future <= target {
                    break;
                }
                remove.push(job.detail.id);
                future = future.saturating_sub(job.detail.bytes);
            }
        }
        remove
    }

    pub fn forget(&mut self, id: Uuid, now: i64) {
        if let Some(job) = self.jobs.remove(&id) {
            if job.detail.end > now {
                let occurrence = Uuid::new_v5(
                    &job.detail.rule,
                    job.detail.programme.id.as_bytes(),
                );
                self.skipped.insert(occurrence, job.detail.end);
            }
            if job.recover_media.is_some() {
                self.history
                    .entry(job.owner)
                    .or_default()
                    .insert(job.identity, now);
            }
        }
        for known in self.history.values_mut() {
            known.retain(|_, t| *t > now - 730 * DAY);
        }
    }

    /// Rehydrate after process loss. Existing chunks are reopened under the
    /// same occurrence id. Never turn a missed block into a success.
    pub fn recover(&mut self, now: i64) {
        for job in self
            .jobs
            .values_mut()
            .filter(|j| j.detail.status == Status::Recording)
        {
            job.interrupted = true;
            job.detail.problem =
                Some("The server restarted during this recording".into());
            job.detail.status = if job.detail.end > now {
                Status::Upcoming
            } else {
                Status::Finalizing
            };
        }
    }
}

#[cfg(test)]
mod tests;
