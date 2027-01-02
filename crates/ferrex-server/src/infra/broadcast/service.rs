//! The guide is paged by visible channels and bounded by wall-clock time.
//! A viewer never sees another account's recording rules or tuner details.
use super::{
    Channel, Problem, Settings, Source,
    catalogue::{self, Change, Snapshot},
    guide::normalized,
    schedule::{Availability, Ledger, Lineups, Saved},
    screens::Screens,
    tuner::{Engine, Hub, Window},
    wire::*,
};
use crate::infra::errors::{AppError, AppResult};
use ferrex_core::{
    application::unit_of_work::AppUnitOfWork,
    domain::content_access::AuthorizedCorpus, types::LibraryId,
};
use parking_lot::RwLock;
use sqlx::PgPool;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tokio::sync::{Mutex, Notify};
use uuid::Uuid;

pub(super) type Freshness = HashMap<Uuid, (Option<i64>, Option<Problem>)>;

pub(crate) struct Service {
    pub(super) config: Settings,
    pub(super) pool: PgPool,
    pub(super) work: Arc<AppUnitOfWork>,
    pub(super) engine: Arc<Engine>,
    pub(super) inspector: Arc<crate::infra::playback::inspector::Inspector>,
    pub(super) playbacks: Arc<crate::infra::playback::service::Playbacks>,
    pub(super) hub: Hub,
    pub(super) schedule: Mutex<Snapshot>,
    pub(super) lineups: RwLock<Lineups>,
    pub(super) status: RwLock<Freshness>,
    pub(super) growing: RwLock<HashMap<Uuid, Window>>,
    pub(super) screens: Screens,
    pub(super) positions: super::positions::Positions,
    pub(super) requests: super::individual::Requests,
    pub(super) wake: Notify,
    pub(super) searches: Arc<tokio::sync::Semaphore>,
    pub(super) imports: Arc<tokio::sync::Semaphore>,
}

pub(super) fn permitted(source: &Source, corpus: &AuthorizedCorpus) -> bool {
    source.allows(corpus.account_id())
        && [false, true].into_iter().all(|episode| {
            corpus
                .permits_library(LibraryId(catalogue::home(source.id, episode)))
        })
}

pub(super) fn storage_error(e: anyhow::Error) -> AppError {
    AppError::internal_logged("Unable to save the recording schedule", e)
}
pub(super) fn unavailable() -> AppError {
    AppError::not_found("The channel or recording is unavailable")
}

pub(super) fn used(ledger: &Ledger) -> u64 {
    ledger
        .jobs
        .values()
        .filter(|job| !job.detail.permanent)
        .map(|job| job.detail.bytes)
        .sum()
}

/// A shared account also carries on-demand streams. Don't count this
/// recorder's own tunes twice. The upstream lease is still authoritative
/// if another viewer starts or stops between this observation and tuning.
fn live_capacity(limit: u16, in_use: u16, tuned: u16) -> u16 {
    limit.saturating_sub(in_use.saturating_sub(tuned))
}

impl Service {
    pub(super) async fn capacity(
        &self,
        source: &Source,
        local: u16,
    ) -> super::Result<u16> {
        let Some(id) = source.origin() else {
            return Ok(local);
        };
        let (total, occupied) = self.engine.accounts.capacity(id).await?;
        Ok(live_capacity(
            total.unwrap_or(u16::MAX),
            occupied,
            self.hub.used(source.id),
        ))
    }

    pub(crate) fn manages(&self, library: Uuid) -> bool {
        self.config.sources.iter().any(|s| {
            [false, true]
                .into_iter()
                .any(|episodic| catalogue::home(s.id, episodic) == library)
        })
    }

    pub(crate) fn overlaps(&self, folder: &std::path::Path) -> bool {
        let root = self.engine.disk.root();
        root.starts_with(folder) || folder.starts_with(root)
    }

    /// A single snapshot for the library list. A filed recording contributes
    /// to its destination size, but the destination stays a normal library.
    pub(crate) async fn inventory(&self) -> HashMap<Uuid, u64> {
        let mut sizes = HashMap::<Uuid, u64>::new();
        for job in self.schedule.lock().await.ledger.jobs.values() {
            if let Some(media) = job.detail.media {
                *sizes.entry(media.library).or_default() += job.detail.bytes;
            }
        }
        sizes
    }

    pub(super) fn source(&self, id: Uuid) -> Option<&Source> {
        self.config.sources.iter().find(|s| s.id == id)
    }
    /// Recorded media has its own library grants. A live connection also
    /// needs the shared origin's current permission, even on a reused feed.
    pub(super) async fn may_tune(&self, source: &Source, user: Uuid) -> bool {
        if source.recordings_only {
            return false;
        }
        match source.origin() {
            Some(id) => self.engine.accounts.may_watch(id, user).await,
            None => true,
        }
    }
    pub(super) async fn channel<'a>(
        &'a self,
        lineups: &'a Lineups,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> AppResult<(&'a Source, &'a Channel, u16)> {
        let station = self
            .config
            .sources
            .iter()
            .filter(|s| permitted(s, corpus))
            .find_map(|s| {
                let d = lineups.get(&s.id)?;
                let c = d.channels.iter().find(|c| c.station.id == id)?;
                Some((s, c, d.streams))
            })
            .ok_or_else(unavailable)?;
        if !self.may_tune(station.0, corpus.account_id()).await {
            return Err(unavailable());
        }
        Ok(station)
    }

    pub(crate) async fn guide(
        &self,
        corpus: &AuthorizedCorpus,
        query: GuideQuery,
        now: i64,
    ) -> AppResult<Guide> {
        let week = query.start.is_none()
            && query.end.is_none()
            && !query.q.trim().is_empty();
        let start = query.start.unwrap_or(if week { now } else { now - 1800 });
        let end = query.end.unwrap_or_else(|| {
            start.saturating_add(if week { 7 * 86400 } else { 4 * 3600 })
        });
        if start < now - 86400
            || end <= start
            || end > now + 21 * 86400
            || end.saturating_sub(start) > 7 * 86400
            || query.q.chars().count() > 160
        {
            return Err(AppError::bad_request(
                "Choose up to seven days within the next three weeks",
            ));
        }
        let user = corpus.account_id();
        let lineups = self.lineups.read().clone();
        let freshness = self.status.read().clone();
        let mut sources = Vec::new();
        let mut initializing = false;
        let mut recordings_available = false;
        let mut allowed = Vec::new();
        for (index, source) in self
            .config
            .sources
            .iter()
            .enumerate()
            .filter(|(_, s)| permitted(s, corpus))
        {
            recordings_available = true;
            if !self.may_tune(source, user).await {
                continue;
            }
            let info = freshness.get(&source.id).copied().unwrap_or_default();
            let directory = lineups.get(&source.id);
            let mut in_use = self.hub.used(source.id);
            let mut streams = Some(directory.map_or(0, |d| d.streams));
            let mut issue = info.1;
            if let Some(id) = source.origin() {
                match self.engine.accounts.capacity(id).await {
                    Ok((total, current)) => {
                        streams = total;
                        in_use = current;
                    }
                    Err(problem) => {
                        issue = Some(problem);
                        streams = Some(0);
                    }
                }
            }
            let problem = issue.map(|e| e.to_string()).or_else(|| {
                let skipped = directory?.skipped;
                (skipped > 0).then(|| format!(
                    "Skipped {skipped} channel(s). Check addresses and allowed origins."
                ))
            });
            initializing |= info.0.is_none()
                && matches!(issue, None | Some(Problem::LoadingGuide));
            sources.push(SourceStatus {
                id: source.id,
                name: source.name.clone(),
                refreshed_at: info.0,
                streams,
                in_use,
                problem,
                can_record: source.can_record(user)
                    && issue != Some(Problem::Login),
            });
            let Some(directory) = directory else {
                continue;
            };
            if issue != Some(Problem::Login) {
                allowed.push((index, directory.clone()));
            }
        }
        let mut guide = Guide {
            version: 1,
            now,
            start,
            end,
            total: 0,
            initializing,
            recordings_available,
            read_only: false,
            checks_airing: true,
            channels: Vec::new(),
            sources,
        };
        // Opening personal Channels needs only this viewer's sources. Do
        // not scan a lineup, read preferences or request programme data.
        if query.limit == Some(0) || allowed.is_empty() {
            return Ok(guide);
        }
        let prefs = self
            .schedule
            .lock()
            .await
            .ledger
            .preferences
            .get(&user)
            .cloned()
            .unwrap_or_default();
        let term = normalized(&query.q);
        // Only a free text search scans programme descriptions. Bound those
        // scans independently of ordinary paging, tuning and the recorder.
        let permit = if term.is_empty() {
            None
        } else {
            Some(
                self.searches
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| unavailable())?,
            )
        };
        // A title search can cross a week of guide text. Never hold the
        // schedule lock or run that scan on the recorder's async executor.
        let (total, channels) = tokio::task::spawn_blocking(move || {
            let mut matches = Vec::new();
            let _permit = permit;
            for (index, directory) in &allowed {
                let index = *index;
                for channel in &directory.channels {
                    let station = &channel.station;
                    let preference =
                        prefs.get(&station.id).copied().unwrap_or_default();
                    if (preference.hidden && !query.show_hidden)
                        || (query.favourites && !preference.favourite)
                        || query.channel.is_some_and(|id| id != station.id)
                    {
                        continue;
                    }
                    let name_matches = term.is_empty()
                        || normalized(&station.name).contains(&term)
                        || normalized(&station.number).contains(&term)
                        || station
                            .group
                            .as_deref()
                            .is_some_and(|s| normalized(s).contains(&term));
                    // A channel name can also match a title later in the
                    // week. Keep the title visible even on a busy station.
                    let title_match = !term.is_empty()
                        && channel
                            .programmes(start, end)
                            .any(|p| search(p, &term));
                    if !name_matches && !title_match {
                        continue;
                    }
                    matches.push((
                        preference
                            .order
                            .map_or((1, channel.order), |pin| (0, pin)),
                        index,
                        channel,
                        preference,
                        !title_match,
                    ));
                }
            }
            matches.sort_by_key(|(n, i, c, _, _)| (*n, *i, c.station.id));
            let total = matches.len();
            let channels = matches
                .into_iter()
                .skip(query.offset)
                .take(query.limit.unwrap_or(40).clamp(1, 100))
                .map(|(_, _, c, pref, all)| {
                    let s = &c.station;
                    Station {
                        id: s.id,
                        source: s.source,
                        name: s.name.clone(),
                        number: s.number.clone(),
                        group: s.group.clone(),
                        favourite: pref.favourite,
                        hidden: pref.hidden,
                        order: pref.order,
                        programmes: c
                            .programmes(start, end)
                            .filter(|p| all || search(p, &term))
                            .take(if week { 32 } else { 512 })
                            .cloned()
                            .collect(),
                    }
                })
                .collect::<Vec<_>>();
            (total, channels)
        })
        .await
        .map_err(|e| {
            AppError::internal_logged("Could not read the guide", e)
        })?;
        for station in &channels {
            if lineups
                .get(&station.source)
                .is_some_and(|d| d.guide_problem == Some(Problem::StationGuide))
            {
                let pending = self.requests.visible(station.source, station.id);
                guide.initializing |= pending && station.programmes.is_empty();
            }
        }
        guide.channels = channels;
        guide.total = total;
        Ok(guide)
    }

    pub(crate) async fn recorder(
        &self,
        corpus: &AuthorizedCorpus,
        now: i64,
        may_update: bool,
    ) -> AppResult<Recorder> {
        let actor = corpus.account_id();
        let visible =
            |id| self.source(id).is_some_and(|s| permitted(s, corpus));
        if !self.config.sources.iter().any(|s| permitted(s, corpus)) {
            return Ok(Recorder {
                now,
                read_only: false,
                storage: Storage::default(),
                rules: vec![],
                recordings: vec![],
                destinations: vec![],
                choices: vec![],
                shelf: vec![],
                saved_rule: None,
            });
        }
        let mut destinations = catalogue::destinations(&self.pool, actor)
            .await
            .map_err(storage_error)?;
        for dest in &mut destinations {
            dest.sources.retain(|id| {
                self.source(*id).is_some_and(|s| {
                    permitted(s, corpus)
                        && s.may_file(actor, dest.id, may_update)
                })
            });
        }
        destinations.retain(|d| !d.sources.is_empty());
        let state = self.schedule.lock().await;
        let ledger = &state.ledger;
        let storage = self.engine.disk.status(used(ledger));
        let mut rules = ledger
            .rules
            .values()
            .filter(|r| r.owner == actor && visible(r.source))
            .map(|r| r.rule.clone())
            .collect::<Vec<_>>();
        rules.sort_by_cached_key(|r| normalized(&r.title));
        let mut recordings = ledger
            .jobs
            .values()
            .filter(|j| {
                visible(j.source)
                    && j.detail.media.as_ref().is_none_or(|m| {
                        corpus.permits_library(LibraryId(m.library))
                    })
            })
            .filter_map(|job| {
                let row = &job.detail;
                if job.owner == actor {
                    return Some(row.clone());
                }
                // Show only editions already published in the viewer's
                // recording library. Never expose a household member's
                // plans, retention choices, errors or links between jobs.
                let media = row.media?;
                if !job.finished()
                    || row.permanent
                    || media.library
                        != catalogue::home(job.source, job.series())
                {
                    return None;
                }
                Some(Recording {
                    id: row.id,
                    shared: true,
                    rule: Uuid::nil(),
                    source: row.source,
                    channel: row.channel,
                    station: row.station.clone(),
                    programme: row.programme.clone(),
                    start: row.programme.start,
                    end: row.programme.end,
                    status: row.status,
                    bytes: row.bytes,
                    duration_ms: row.duration_ms,
                    media: Some(media),
                    protected: false,
                    permanent: false,
                    recover_until: None,
                    problem: None,
                    overlaps: Vec::new(),
                })
            })
            .collect::<Vec<_>>();
        let mut choices = Vec::new();
        for row in &recordings {
            if row.status == Status::Conflict
                && self.source(row.source).is_some_and(|s| s.can_record(actor))
            {
                choices.extend(row.overlaps.iter().filter_map(|other| {
                    ledger.choice(actor, row.id, *other, now)
                }));
            }
        }
        drop(state);
        self.warn_about_connections(&mut recordings, now).await;
        warn_about_space(
            &mut recordings,
            now,
            storage.quota.saturating_sub(storage.used),
            self.engine.disk.writable(),
        );
        recordings.sort_by_key(|r| match r.status {
            Status::Recording | Status::Finalizing => (0, r.start),
            Status::Conflict => (1, r.start),
            Status::Upcoming => (2, r.start),
            Status::Failed | Status::Partial => (3, -r.start),
            Status::Completed => (4, -r.start),
            Status::Cancelled | Status::Deleted => (5, -r.start),
        });
        // Read after releasing the scheduler. No playback information enters
        // durable jobs or another household member's response.
        let shelf = super::shelf::build(&self.pool, corpus, &recordings)
            .await
            .map_err(storage_error)?;
        Ok(Recorder {
            now,
            read_only: false,
            storage,
            shelf,
            saved_rule: None,
            rules,
            recordings,
            destinations,
            choices,
        })
    }

    /// On-demand sessions can end at any time. Report current contention
    /// on imminent bookings without marking a future recording as lost.
    async fn warn_about_connections(&self, items: &mut [Recording], now: i64) {
        let mut checked = HashMap::new();
        for row in items.iter_mut().filter(|j| {
            j.status == Status::Upcoming
                && j.start <= now + 90
                && j.end > now
                && j.problem.is_none()
        }) {
            let Some(source) = self
                .source(row.source)
                .filter(|s| !s.recordings_only && s.origin().is_some())
            else {
                continue;
            };
            if source.share && self.hub.tuned(row.channel) {
                continue;
            }
            let available = if let Some(cached) = checked.get(&source.id) {
                *cached
            } else {
                let actual = self.capacity(source, 0).await;
                checked.insert(source.id, actual);
                actual
            };
            row.problem = match available {
                Ok(0) => Some(
                    "All provider connections are in use. Stop a stream to make room. The recorder will keep trying.".into(),
                ),
                Err(problem) => Some(problem.to_string()),
                _ => None,
            };
        }
    }

    pub(crate) async fn command(
        &self,
        corpus: &AuthorizedCorpus,
        command: Command,
        now: i64,
        may_update: bool,
    ) -> AppResult<Option<Uuid>> {
        let actor = corpus.account_id();
        let mut saved_rule = None;
        let limits = self.availability().await;
        let mut state = self.schedule.lock().await;
        let mut next = state.ledger.clone();
        let lineups = self.lineups.read().clone();
        let mut change = None;
        let mut selection = None;
        let mut destination = None;
        let visible =
            |id| self.source(id).is_some_and(|s| permitted(s, corpus));
        let may_record = |id| {
            self.source(id)
                .is_some_and(|s| permitted(s, corpus) && s.can_record(actor))
        };
        match command {
            Command::Preference {
                channel,
                preference,
            } => {
                self.channel(&lineups, corpus, channel).await?;
                next.prefer(actor, channel, preference);
            }
            Command::Schedule {
                request,
                channel,
                schedule,
                expected_airing,
                options,
            } => {
                // Recognize an acknowledged schedule even if the guide has
                // rolled forward since a client lost the original response.
                let key = Saved::key(actor, request);
                saved_rule = Some(key);
                if let Some(saved) = next
                    .previous(key, channel, &schedule, options)
                    .map_err(AppError::conflict)?
                {
                    return if may_record(saved.source) {
                        Ok(Some(key))
                    } else {
                        Err(unavailable())
                    };
                }
                let (source, c, _) =
                    self.channel(&lineups, corpus, channel).await?;
                if !source.can_record(actor) {
                    return Err(AppError::forbidden(
                        "Recording is disabled for this source",
                    ));
                }
                // Check after idempotency. A retry can arrive after the airing ended.
                // Comparing the title also covers a guide correction in the same slot.
                if let Some(expected) = expected_airing {
                    let listing = match &schedule {
                        Schedule::Now { .. } => c.station.at(now),
                        Schedule::Programme { programme }
                        | Schedule::Series { programme, .. } => c
                            .station
                            .programmes
                            .iter()
                            .find(|p| p.id == *programme),
                        Schedule::Timer { .. } => {
                            return Err(AppError::bad_request(
                                "A manual timer has no guide listing to confirm",
                            ));
                        }
                    };
                    if listing.map(AirTime::from) != Some(expected) {
                        return Err(AppError::conflict(
                            "The listing changed. Refresh and check the programme before recording.",
                        ));
                    }
                }
                let saved =
                    Saved::new(actor, request, c, schedule, options, now)
                        .map_err(AppError::bad_request)?;
                if let Some(target) = options.destination {
                    destination = Some((source.id, target, saved.series()));
                }
                next.add(saved).map_err(AppError::conflict)?;
            }
            Command::Revise {
                rule,
                options,
                new_only,
            } => {
                let saved = next
                    .rules
                    .get(&rule)
                    .filter(|s| s.owner == actor && may_record(s.source))
                    .ok_or_else(unavailable)?;
                if let Some(target) = options.destination {
                    destination = Some((saved.source, target, saved.series()));
                }
                if !self
                    .may_tune(
                        self.source(saved.source).ok_or_else(unavailable)?,
                        actor,
                    )
                    .await
                {
                    return Err(unavailable());
                }
                saved_rule = Some(rule);
                next.revise(actor, rule, options, new_only)
                    .map_err(AppError::bad_request)?;
            }
            Command::RecordInstead { choice } => {
                let job = next
                    .jobs
                    .get(&choice.record.id)
                    .filter(|j| j.owner == actor && may_record(j.source))
                    .ok_or_else(unavailable)?;
                if !self
                    .may_tune(
                        self.source(job.source).ok_or_else(unavailable)?,
                        actor,
                    )
                    .await
                {
                    return Err(unavailable());
                }
                if limits.incomplete {
                    return Err(AppError::conflict(
                        "Could not verify tuner access. Nothing was skipped. Try again.",
                    ));
                }
                selection = Some(choice);
            }
            Command::CancelRule { rule } => {
                if !next
                    .rules
                    .get(&rule)
                    .is_some_and(|s| s.owner == actor && visible(s.source))
                {
                    return Err(unavailable());
                }
                next.cancel_rule(actor, rule, now)
                    .map_err(AppError::bad_request)?;
            }
            Command::Cancel { recording }
            | Command::Protect { recording, .. }
            | Command::Retain { recording, .. }
            | Command::Delete { recording }
            | Command::Restore { recording }
            | Command::Retry { recording } => {
                let job = next
                    .jobs
                    .get_mut(&recording)
                    .filter(|j| j.owner == actor && visible(j.source))
                    .ok_or_else(unavailable)?;
                match command {
                    Command::Cancel { .. } if job.scheduled() => {
                        job.detail.status = Status::Cancelled;
                        job.detail.problem = None;
                    }
                    Command::Cancel { .. }
                        if job.detail.status == Status::Recording =>
                    {
                        job.detail.end = now;
                        job.detail.status = Status::Finalizing;
                        job.interrupted = true;
                        job.detail.problem =
                            Some("Stopped before the scheduled end".into());
                    }
                    Command::Protect { protected, .. }
                        if !job.detail.permanent
                            && job.detail.status != Status::Deleted =>
                    {
                        job.detail.protected = protected;
                    }
                    Command::Retain { library, .. }
                        if job.finished()
                            && !job.detail.permanent
                            && job.detail.media.is_some() =>
                    {
                        destination = Some((job.source, library, job.series()));
                        change = Some(Change::Retain(recording, library));
                    }
                    Command::Delete { .. } => job
                        .trash(
                            now + i64::from(self.config.storage.trash_hours)
                                * 3600,
                        )
                        .map_err(AppError::conflict)?,
                    Command::Restore { .. } => {
                        job.restore(now).map_err(AppError::conflict)?
                    }
                    Command::Retry { .. }
                        if may_record(job.source)
                            && matches!(
                                job.detail.status,
                                Status::Failed
                                    | Status::Conflict
                                    | Status::Cancelled
                            ) =>
                    {
                        job.detail.status = if job.detail.end > now {
                            Status::Upcoming
                        } else if job.detail.bytes > 0 {
                            Status::Finalizing
                        } else {
                            return Err(AppError::conflict(
                                "The airing has ended. Choose another time in the guide.",
                            ));
                        };
                        job.detail.problem = None;
                    }
                    _ => {
                        return Err(AppError::conflict(
                            "This action is unavailable for the current recording state",
                        ));
                    }
                }
            }
        }
        if let Some((source, target, series)) = destination {
            if !self
                .source(source)
                .is_some_and(|s| s.may_file(actor, target, may_update))
            {
                return Err(AppError::forbidden(
                    "This source cannot add recordings to that library",
                ));
            }
            let choices = catalogue::destinations(&self.pool, actor)
                .await
                .map_err(storage_error)?;
            if !choices.iter().any(|d| {
                d.id == target
                    && d.series == series
                    && d.sources.contains(&source)
            }) {
                return Err(AppError::conflict(
                    "Choose a compatible library with the same or a narrower audience",
                ));
            }
        }
        self.plan(&mut next, &lineups, &limits, now);
        if let Some(choice) = selection {
            next.record_instead(actor, choice, now, |trial| {
                self.plan(trial, &lineups, &limits, now)
            })
            .map_err(AppError::conflict)?;
        }
        catalogue::commit(&self.pool, &self.engine.disk, &mut state, next, change)
            .await
            .map_err(|e| {
                if matches!(change, Some(Change::Retain(..))) {
                    tracing::warn!(error = ?e, "Recording filing was rolled back");
                    AppError::conflict(
                        "Nothing changed. Check the library type, audience and recording availability.",
                    )
                } else {
                    storage_error(e)
                }
            })?;
        self.screens.follow(&state.ledger);
        self.wake.notify_one();
        Ok(saved_rule)
    }

    /// Check current access once per source and recording owner. Otherwise a
    /// revoked high-priority rule could reserve a tuner throughout a valid
    /// airing. Bound this advisory work and check again at admission.
    pub(super) async fn availability(&self) -> Availability {
        use futures_util::{StreamExt, stream};
        let pairs = {
            let state = self.schedule.lock().await;
            let mut pairs = state
                .ledger
                .jobs
                .values()
                .filter(|job| job.scheduled())
                .map(|job| (job.detail.start, job.source, job.owner))
                .collect::<Vec<_>>();
            // Include rules that may produce their first episode this cycle.
            pairs.extend(
                state
                    .ledger
                    .rules
                    .values()
                    .filter(|r| r.recurring())
                    .map(|r| (i64::MAX, r.source, r.owner)),
            );
            pairs.sort_unstable();
            let mut seen = HashSet::new();
            pairs
                .into_iter()
                .filter_map(|(_, source, owner)| {
                    let key = (source, owner);
                    seen.insert(key).then_some(key)
                })
                .collect::<Vec<_>>()
        };
        let mut denied = HashSet::new();
        let check = async {
            let mut checks = stream::iter(pairs)
                .map(|(source, owner)| async move {
                    ((source, owner), self.can_record(source, owner).await)
                })
                .buffer_unordered(4);
            while let Some((key, allowed)) = checks.next().await {
                if !allowed {
                    denied.insert(key);
                }
            }
        };
        let (streams, permissions) = tokio::join!(
            self.provider_limits(),
            tokio::time::timeout(std::time::Duration::from_millis(500), check),
        );
        Availability {
            streams,
            denied,
            incomplete: permissions.is_err(),
        }
    }

    /// Check the effective account limits in bulk, outside the schedule lock.
    /// A sluggish provider store must not stall capture. Actual admission is
    /// always decided by the shared slot manager at tune time.
    pub(super) async fn provider_limits(&self) -> HashMap<Uuid, u16> {
        if !self
            .config
            .sources
            .iter()
            .any(|source| !source.recordings_only && source.origin().is_some())
        {
            return HashMap::new();
        }
        tokio::time::timeout(
            std::time::Duration::from_millis(500),
            self.engine.accounts.limits(),
        )
        .await
        .unwrap_or_default()
    }
    pub(super) fn plan(
        &self,
        ledger: &mut Ledger,
        lineups: &Lineups,
        limits: &Availability,
        now: i64,
    ) {
        ledger.expand(lineups, now, |id| {
            self.source(id).is_some_and(|s| !s.recordings_only)
        });
        let space = self.engine.disk.status(used(ledger)).available > 0;
        ledger.forecast(&self.config, lineups, limits, space, now);
    }
}

/// These estimates are display-only. Never cancel a job, expire media or
/// expose another viewer's schedule based on a projected bitrate.
fn warn_about_space(
    rows: &mut [Recording],
    now: i64,
    quota_left: u64,
    disk_left: u64,
) {
    let mut measured = HashMap::<Uuid, (u64, u64)>::new();
    for row in rows.iter().filter(|row| {
        matches!(
            row.status,
            Status::Recording | Status::Completed | Status::Partial
        ) && row.duration_ms >= 10_000
            && row.bytes > 0
            && row.end >= now - 14 * 86400
    }) {
        let (bytes, ms) = measured.entry(row.channel).or_default();
        *bytes = bytes.saturating_add(row.bytes);
        *ms = ms.saturating_add(row.duration_ms);
    }
    let mut due = rows
        .iter_mut()
        .filter(|row| {
            matches!(row.status, Status::Upcoming | Status::Recording)
                && row.start < now + 86400
                && row.end > now
        })
        .collect::<Vec<_>>();
    due.sort_by_key(|row| row.start);
    let mut expected = 0;
    for row in due {
        let Some((bytes, ms)) = measured.get(&row.channel).copied() else {
            continue;
        };
        let length = row.end.saturating_sub(row.start.max(now)).max(0) as u64;
        let extra = bytes.saturating_mul(length).saturating_mul(1000) / ms;
        expected = u64::saturating_add(expected, extra);
        // The raw parts remain until a complete file has been installed.
        let needed = expected.saturating_add(extra).saturating_add(row.bytes);
        if row.problem.is_none()
            && (expected > quota_left || needed > disk_left)
        {
            let limit = if expected > quota_left {
                "recording quota"
            } else {
                "free space while finishing the file"
            };
            row.problem = Some(format!(
                "At this channel's recent rate, recordings due within a day may exceed {limit}. Free space or adjust the schedule. Ferrex will still try to record."
            ));
        }
    }
}

fn search(p: &Programme, term: &str) -> bool {
    normalized(&p.title).contains(term)
        || p.subtitle
            .as_deref()
            .is_some_and(|s| normalized(s).contains(term))
        || p.description
            .as_deref()
            .is_some_and(|s| normalized(s).contains(term))
        || p.categories.iter().any(|s| normalized(s).contains(term))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_capacity_reserves_only_the_connections_used_outside_the_live_pool()
     {
        assert_eq!(live_capacity(3, 3, 1), 1); // viewer can yield to recording
        assert_eq!(live_capacity(3, 3, 0), 0); // only other consumers
        assert_eq!(live_capacity(3, 2, 1), 2);
        assert_eq!(live_capacity(2, 0, 1), 2); // opening the first connection
        assert_eq!(live_capacity(1, 3, 1), 0); // operator lowered the limit
    }
    #[test]
    fn measured_space_warnings_include_temp_files_without_scheduling_or_expiring_anything()
     {
        let channel = Uuid::new_v4();
        let now = 1_800_000_000;
        let mut history = Recording {
            overlaps: Vec::new(),
            id: Uuid::new_v4(),
            source: Uuid::new_v4(),
            rule: Uuid::new_v4(),
            channel,
            station: "Weather".into(),
            start: now - 3600,
            end: now,
            status: Status::Completed,
            programme: Programme {
                end_inferred: false,
                id: Uuid::new_v4(),
                start: now - 3600,
                end: now,
                title: "Weather".into(),
                genre: Genre::News,
                subtitle: None,
                description: None,
                season: None,
                episode: None,
                date: None,
                new: None,
                categories: vec![],
            },
            media: None,
            problem: None,
            shared: false,
            protected: false,
            permanent: false,
            recover_until: None,
            bytes: 1 << 30,
            duration_ms: 3_600_000,
        };
        let mut next = history.clone();
        next.id = Uuid::new_v4();
        next.status = Status::Upcoming;
        next.start = now + 60;
        next.end = next.start + 3600;
        next.bytes = 0;
        next.duration_ms = 0;
        let mut rows = [history.clone(), next.clone()];
        warn_about_space(&mut rows, now, 2 << 30, 1500 << 20);
        assert!(rows[1].problem.as_ref().unwrap().contains("finishing"));
        assert_eq!(rows[1].status, Status::Upcoming);
        assert_eq!(rows[0], history);
        rows[1] = next.clone();
        warn_about_space(&mut rows, now, 512 << 20, 4 << 30);
        assert!(rows[1].problem.as_ref().unwrap().contains("quota"));
        rows[1] = next;
        history.channel = Uuid::new_v4();
        rows[0] = history;
        warn_about_space(&mut rows, now, 512 << 20, 512 << 20);
        assert!(rows[1].problem.is_none());
    }
}
